use chrono::{NaiveDate, TimeZone, Utc};
use serde_json::Value;

use super::cut::{notice, position, stages, CutState, Seen, Stage, Wait};
use super::files::{changed, listing, Changed, ListingFailed};
use super::ops::{
    campaign_send, dataset_deletion, release, source_deletion, CampaignSend, DatasetDeletion,
    Release, SourceDeletion,
};
use super::*;

fn day() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 12, 24).unwrap()
}

fn open_cut(chain: &[&str]) -> CutState {
    CutState {
        dataset: "asesores".into(),
        cut: Some(day()),
        state: Some("extracting".into()),
        run: 1,
        fired_at: Some(Utc.with_ymd_and_hms(2026, 12, 24, 13, 0, 0).unwrap()),
        chain: Some(chain.iter().map(|s| (*s).to_owned()).collect()),
        started: true,
        source: Some("sqlserver".into()),
        table: Some("DMBdAgencias.dbo.Asesores".into()),
        ..CutState::default()
    }
}

fn seen(kind: &str, done: bool) -> Seen {
    Seen {
        kind: kind.into(),
        done,
    }
}

fn es(v: &Value) -> &str {
    v["es"].as_str().unwrap()
}

/// Every body as the core takes it (core decision 0113): both languages,
/// the lengths, a key it accepts, facts of one line.
fn valid(n: &Notice) {
    assert!(n.key.starts_with("quality:"), "{}", n.key);
    assert!(n.key.len() <= MAX_KEY);
    assert!(n
        .key
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"._:~-".contains(&b)));
    let b = &n.body;
    assert!(["running", "done", "failed", "notice"].contains(&b["state"].as_str().unwrap()));
    for lang in ["es", "en"] {
        let t = b["title"][lang].as_str().unwrap();
        assert!(!t.is_empty() && t.chars().count() <= 200);
        assert!(!t.contains("quality.notifications"), "a missing text: {t}");
        if let Some(d) = b["detail"][lang].as_str() {
            assert!(d.chars().count() <= 2000);
            assert!(!d.contains("quality.notifications"), "a missing text: {d}");
        }
        if let Some(s) = b["progress"]["stage"][lang].as_str() {
            assert!(s.chars().count() <= 100);
            assert!(!s.contains("quality.notifications"), "a missing text: {s}");
        }
    }
    if let Some(p) = b.get("progress") {
        assert_eq!(p.get("step").is_some(), p.get("steps").is_some());
        if let (Some(step), Some(steps)) = (p["step"].as_u64(), p["steps"].as_u64()) {
            assert!(1 <= step && step <= steps && steps <= 1000);
        }
    }
    let facts = b["facts"].as_array().cloned().unwrap_or_default();
    assert!(facts.len() <= 12);
    for f in facts {
        assert!(f["label"]["es"].as_str().unwrap().chars().count() <= 60);
        assert!(!f["label"]["en"]
            .as_str()
            .unwrap()
            .contains("quality.notifications"));
        let v = f["value"].as_str().unwrap();
        assert!(v.chars().count() <= 300 && !v.contains('\n') && !v.contains('<'));
    }
    if let Some(l) = b["link"].as_str() {
        assert!(l.starts_with("/apps/quality") && !l.contains("//") && !l.contains(' '));
    }
}

#[test]
fn a_key_holds_only_what_the_core_takes() {
    assert_eq!(
        key("cut", &["asesores", "2026-12-24"]),
        "quality:cut:asesores:2026-12-24"
    );
    assert_eq!(key("x", &["a b/ñ"]), "quality:x:a~20b~2F~C3~B1");
    assert!(key("x", &[&"y".repeat(400)]).len() <= MAX_KEY);
}

#[test]
fn a_chain_counts_the_stages_a_person_reads() {
    let sql = [
        "catalog",
        "prepare",
        "fingerprint",
        "extract",
        "derive",
        "domains",
        "evaluate",
    ];
    let sql: Vec<String> = sql.iter().map(|s| (*s).to_owned()).collect();
    assert_eq!(
        stages(Some(&sql)),
        vec![
            Stage::Prepare,
            Stage::Extract,
            Stage::Derive,
            Stage::Evaluate
        ]
    );
    let files: Vec<String> = ["prepare", "convert", "extract", "derive", "evaluate"]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
    assert_eq!(stages(Some(&files)).len(), 5);
    assert_eq!(stages(None).len(), 4);
}

#[test]
fn a_running_cut_advances_step_by_step() {
    let mut c = open_cut(&["prepare", "extract", "derive", "evaluate"]);
    assert_eq!(position(&c), Some((Stage::Prepare, 1, 4)));
    c.seen = vec![seen("prepare", false)];
    assert_eq!(position(&c), Some((Stage::Prepare, 1, 4)));
    c.seen = vec![seen("prepare", true)];
    assert_eq!(position(&c), Some((Stage::Extract, 2, 4)));
    c.seen.push(seen("extract", true));
    c.seen.push(seen("derive", false));
    assert_eq!(position(&c), Some((Stage::Derive, 3, 4)));
    c.seen.push(seen("evaluate", false));
    let n = notice(&c).unwrap();
    valid(&n);
    assert_eq!(n.body["state"], "running");
    assert_eq!(n.body["progress"]["step"], 4);
    assert_eq!(n.body["progress"]["steps"], 4);
    assert_eq!(es(&n.body["progress"]["stage"]), "Evaluando las reglas");
    assert_eq!(n.body["audience"]["action"], "quality:ViewPipelines");
    assert_eq!(n.body["audience"]["resource"], "pipeline/asesores");
    assert_eq!(n.body["link"], "/apps/quality?runs=asesores");
    assert!(n.version.is_none() && !n.removable);
}

#[test]
fn a_files_cut_has_its_conversion_as_a_step() {
    let mut c = open_cut(&["prepare", "convert", "extract", "derive", "evaluate"]);
    c.seen = vec![seen("prepare", true)];
    assert_eq!(position(&c), Some((Stage::Convert, 2, 5)));
}

#[test]
fn a_waiting_cut_says_what_it_waits_for() {
    let mut c = open_cut(&["prepare", "extract", "evaluate"]);
    c.started = false;
    c.wait = Some(Wait {
        reason: "waits_for_reference".into(),
        subject: Some("asesores".into()),
    });
    let n = notice(&c).unwrap();
    valid(&n);
    assert_eq!(
        es(&n.body["progress"]["stage"]),
        "Esperando el corte de hoy de asesores"
    );
    assert!(n.body["progress"].get("step").is_none());
    // A refusal while running keeps its step.
    let mut c = open_cut(&["prepare", "extract", "evaluate"]);
    c.seen = vec![seen("prepare", true), seen("extract", true)];
    c.wait = Some(Wait {
        reason: "reference_cut_running".into(),
        subject: None,
    });
    let n = notice(&c).unwrap();
    valid(&n);
    assert_eq!(n.body["progress"]["step"], 3);
    assert!(es(&n.body["progress"]["stage"]).starts_with("Esperando"));
    // Only a fire waiting, no cut opened: removed if it never opens.
    let w = CutState {
        dataset: "clientes".into(),
        cut: Some(day()),
        wait: Some(Wait {
            reason: "waits_for_file".into(),
            subject: None,
        }),
        ..CutState::default()
    };
    let n = notice(&w).unwrap();
    valid(&n);
    assert!(n.removable);
    assert_eq!(
        es(&n.body["progress"]["stage"]),
        "Esperando un archivo nuevo"
    );
}

#[test]
fn a_done_cut_says_what_it_evaluated() {
    let mut c = open_cut(&["prepare", "extract", "evaluate"]);
    c.state = Some("done".into());
    c.records = Some(970);
    c.rules = Some((49, 3, 12));
    c.rows_read = Some(970);
    c.rows_loaded = Some(970);
    let n = notice(&c).unwrap();
    valid(&n);
    assert_eq!(n.body["state"], "done");
    assert!(n.body.get("progress").is_none());
    assert!(
        es(&n.body["detail"]).contains("Registros evaluados: 970. Reglas con hallazgos: 3 de 49")
    );
    assert_eq!(n.version.as_deref(), Some(super::cut::version(&c).as_str()));
    let facts = n.body["facts"].as_array().unwrap();
    assert!(facts.iter().any(|f| f["value"] == "3 / 49"));
}

#[test]
fn a_failed_cut_says_why() {
    let mut c = open_cut(&["prepare", "extract", "evaluate"]);
    c.state = Some("failed".into());
    c.failed_at = Some("extract".into());
    c.error = Some("source_column_gone".into());
    c.detail = Some("Table 'x' does not exist".into());
    let n = notice(&c).unwrap();
    valid(&n);
    assert_eq!(n.body["state"], "failed");
    let d = es(&n.body["detail"]);
    // Laid out as the cuts dialog's failure block: step and class, the
    // cause, what to do, the engine's words.
    assert!(
        d.starts_with("Falló al extraer · source_column_gone\n\nLa fuente ya no tiene una columna"),
        "{d}"
    );
    assert!(d.contains("\n\nQué hacer: Restaurarla en la fuente"), "{d}");
    assert!(d.contains("El motor dijo: Table 'x' does not exist"));
    assert!(n.body["detail"]["en"]
        .as_str()
        .unwrap()
        .contains("The engine said"));
    // A code the catalog lacks is named.
    c.error = Some("brand_new_code".into());
    c.failed_at = Some("somewhere".into());
    let n = notice(&c).unwrap();
    assert!(es(&n.body["detail"]).starts_with("Falló · brand_new_code\n\nCódigo «brand_new_code»"));
    // A person's cut carries its request's id as its reference.
    c.request_id = Some("18ef39a2b133c937".into());
    let n = notice(&c).unwrap();
    let facts = n.body["facts"].as_array().unwrap();
    assert!(facts
        .iter()
        .any(|f| f["value"] == "18ef39a2b133c937" && f["label"]["es"] == "Referencia"));
}

#[test]
fn a_reason_is_cut_where_what_to_do_begins() {
    use super::cut::split_reason;
    assert_eq!(
        split_reason("la fuente cambió; listarla de nuevo"),
        ("La fuente cambió".into(), Some("Listarla de nuevo".into()))
    );
    assert_eq!(
        split_reason("el reloj va atrasado. Revisar los relojes"),
        (
            "El reloj va atrasado".into(),
            Some("Revisar los relojes".into())
        )
    );
    assert_eq!(split_reason("sin permiso"), ("Sin permiso".into(), None));
    assert_eq!(split_reason("v1.2 falló"), ("v1.2 falló".into(), None));
}

#[test]
fn a_cut_refused_for_a_missing_reference_names_it() {
    let mut c = open_cut(&["prepare", "extract", "derive", "domains", "evaluate"]);
    c.dataset = "clientes_naturales".into();
    c.state = Some("failed".into());
    c.failed_at = Some("evaluate".into());
    c.error = Some("reference_cut_missing".into());
    c.reference = Some("detallado_operaciones".into());
    let n = notice(&c).unwrap();
    valid(&n);
    let d = es(&n.body["detail"]);
    assert!(
        d.starts_with(
            "Falló al evaluar · reference_cut_missing\n\ndetallado_operaciones, que sus reglas consultan, no tuvo corte"
        ),
        "{d}"
    );
    assert!(!d.contains("motor"), "{d}");
    let en = n.body["detail"]["en"].as_str().unwrap();
    assert!(
        en.contains("detallado_operaciones, which its rules read, had no cut"),
        "{en}"
    );
    // Without the dataset kept, the general words.
    c.reference = None;
    let n = notice(&c).unwrap();
    let d = es(&n.body["detail"]);
    assert!(d.to_lowercase().contains("falta el corte de hoy"), "{d}");
}

#[test]
fn a_failed_listing_is_told_and_removable() {
    let n = listing(&ListingFailed {
        source: "pw_flujo".into(),
        error: "location_denied".into(),
        listed_at: Utc::now(),
    });
    valid(&n);
    assert_eq!(n.body["state"], "failed");
    assert!(n.removable);
    assert_eq!(n.body["audience"]["resource"], "source/pw_flujo");
    assert_eq!(n.key, "quality:files-listing:pw_flujo");
}

#[test]
fn changed_files_are_a_notice_for_who_manages_the_source() {
    assert!(changed(&Changed {
        source: "s".into(),
        set: "v".into(),
        files: 0,
        newest: None,
    })
    .is_none());
    let n = changed(&Changed {
        source: "pw_flujo".into(),
        set: "ventas".into(),
        files: 2,
        newest: Some("ventas_2026-12-24.csv".into()),
    })
    .unwrap();
    valid(&n);
    assert_eq!(n.key, "quality:file-changed:pw_flujo:ventas");
    assert_eq!(n.body["state"], "notice");
    assert_eq!(n.body["audience"]["action"], "quality:ManageSources");
    assert!(es(&n.body["detail"]).starts_with("2 archivos"));
    assert_eq!(
        n.body["link"],
        "/apps/quality/sources/pw_flujo/files?tab=conjuntos"
    );
    assert!(n.removable);
}

#[test]
fn deletions_run_then_end() {
    let mut d = SourceDeletion {
        id: "0e5c3c8e-aaaa-bbbb-cccc-000000000000".into(),
        source: "entregas".into(),
        objects_removed: 9,
        tries: 1,
        last_error: None,
        done: false,
    };
    let n = source_deletion(&d);
    valid(&n);
    assert_eq!(n.body["state"], "running");
    assert_eq!(n.key, "quality:source-deletion:entregas:0e5c3c8e");
    d.last_error = Some("lake unavailable".into());
    d.tries = 3;
    assert_eq!(source_deletion(&d).body["state"], "failed");
    d.done = true;
    let n = source_deletion(&d);
    valid(&n);
    assert_eq!(n.body["state"], "done");
    let mut g = DatasetDeletion {
        id: "1234567890".into(),
        dataset: "ventas".into(),
        mode: "all".into(),
        gold_done: false,
        restored: false,
    };
    assert_eq!(dataset_deletion(&g).body["state"], "running");
    g.gold_done = true;
    assert_eq!(dataset_deletion(&g).body["state"], "done");
    g.mode = "keep".into();
    g.gold_done = false;
    let n = dataset_deletion(&g);
    valid(&n);
    assert_eq!(n.body["state"], "done");
    assert_eq!(n.body["audience"]["action"], "quality:ManageDatasets");
}

#[test]
fn a_release_waits_for_whoever_approves() {
    let n = release(&Release {
        version: "0.1.3".into(),
        datasets: vec!["asesores".into(), "clientes".into()],
        conflicts: 2,
    });
    valid(&n);
    assert_eq!(n.body["state"], "notice");
    // Approving takes every dataset's ApproveRules: for the administrators.
    assert_eq!(n.body["audience"], "admin");
    assert!(es(&n.body["detail"]).contains("2 conflictos"));
    assert!(n.removable);
    let one = release(&Release {
        version: "0.1.3".into(),
        datasets: vec!["asesores".into()],
        conflicts: 0,
    });
    valid(&one);
    assert_eq!(one.body["audience"]["action"], "quality:ApproveRules");
    assert_eq!(one.body["audience"]["resource"], "catalog/asesores");
    let none = release(&Release {
        version: "0.1.4".into(),
        datasets: vec![],
        conflicts: 0,
    });
    valid(&none);
    assert_eq!(none.body["audience"], "admin");
}

#[test]
fn a_campaign_send_counts_its_mails() {
    let mut s = CampaignSend {
        campaign: "5034d6c8-0000-0000-0000-000000000000".into(),
        name: "Campaña inicial".into(),
        send: "start".into(),
        occasion: "start".into(),
        datasets: vec!["clientes_naturales".into()],
        queued: 300,
        sent: 50,
        failed: 2,
        not_notified: 0,
        queued_at: Utc::now(),
    };
    let n = campaign_send(&s).unwrap();
    valid(&n);
    assert_eq!(n.body["state"], "running");
    assert!(
        es(&n.body["detail"]).starts_with("Envío de inicio."),
        "{}",
        n.body["detail"]
    );
    assert!(n.body["detail"]["en"]
        .as_str()
        .unwrap()
        .starts_with("Start send."));
    assert!(!n.body["facts"].to_string().contains("\"start\""));
    assert_eq!(n.body["progress"]["step"], 52);
    assert_eq!(n.body["progress"]["steps"], 352);
    s.queued = 0;
    let n = campaign_send(&s).unwrap();
    valid(&n);
    assert_eq!(n.body["state"], "done");
    assert!(n.version.is_some());
    s.queued = 5000;
    assert!(campaign_send(&s).unwrap().body["progress"]
        .get("step")
        .is_none());
    s.queued = 0;
    s.sent = 0;
    s.failed = 0;
    s.not_notified = 0;
    assert!(campaign_send(&s).is_none());
}

#[test]
fn a_series_out_of_range_is_one_removable_notice() {
    use super::loads::{load, MeasureNews, RowsNews, SeriesNews};
    let mut s = SeriesNews {
        source: "entregas".into(),
        table: "movs".into(),
        open: 2,
        rows: Some(RowsNews {
            dataset: "movimientos".into(),
            cut: day(),
            loaded: 12,
            low: Some(90.0),
            high: Some(110.0),
            direction: "down".into(),
            level_shift: false,
        }),
        measures: vec![MeasureNews {
            measure: "duration".into(),
            dataset: "movimientos".into(),
            cut: day(),
            value: 600_000.0,
            high: Some(120_000.0),
            level_shift: false,
        }],
    };
    let n = load(&s).unwrap();
    valid(&n);
    assert_eq!(n.key, "quality:load-anomaly:entregas:movs");
    assert!(n.removable);
    assert_eq!(n.body["audience"]["resource"], "source/entregas");
    assert_eq!(n.body["link"], "/apps/quality/sources/entregas/monitoring");
    let es = es(&n.body["detail"]);
    assert!(es.contains("12"), "{es}");
    assert!(es.contains("10.0"), "{es}");
    assert!(es.contains('2'), "{es}");
    s.rows = None;
    s.measures.clear();
    assert!(load(&s).is_none());
}

#[test]
fn the_same_body_has_the_same_digest() {
    let c = open_cut(&["prepare", "extract", "evaluate"]);
    let a = notice(&c).unwrap();
    let b = notice(&c).unwrap();
    assert_eq!(digest(&a.body), digest(&b.body));
}

#[test]
fn a_fact_value_is_one_plain_line() {
    assert_eq!(fact_value("a\nb<i>[x](y)"), "a b‹i>[x] (y)");
    assert_eq!(fact_value(&"z".repeat(400)).chars().count(), 300);
}

#[test]
fn a_cut_stopped_on_changed_files_names_them() {
    use super::cut::{held_files, unreadable_table};
    assert_eq!(
        held_files("file planos/a.txt: file_width_changed"),
        Some(vec![("planos/a.txt".into(), "file_width_changed".into())])
    );
    assert_eq!(
        held_files("file a.csv: file_columns_missing: x, y; file b.csv: file_width_changed")
            .map(|h| h.len()),
        Some(2)
    );
    assert_eq!(held_files("Table x does not exist"), None);
    assert_eq!(
        unreadable_table("Error processing metadata for table qd.t_silver.planos. Caused by"),
        Some("qd.t_silver.planos".into())
    );
    let mut c = open_cut(&["prepare", "convert", "extract", "derive", "evaluate"]);
    c.dataset = "planos".into();
    c.state = Some("failed".into());
    c.failed_at = Some("convert".into());
    c.error = Some("file_structure_changed".into());
    c.detail = Some("file planos/plano_20261228.txt: file_width_changed".into());
    let n = notice(&c).unwrap();
    let d = es(&n.body["detail"]);
    assert!(
        d.contains(
            "El archivo planos/plano_20261228.txt cambió de estructura (file_width_changed)"
        ),
        "{d}"
    );
}

#[test]
fn an_all_of_audience_falls_back_to_its_kind_for_an_older_core() {
    let m = "quality:ManageSources";
    let all = super::audience_all(&[(m, "source/a"), (m, "source/b")]);
    assert_eq!(all["all"][1]["resource"], "source/b");
    assert_eq!(
        super::older_audience(&all),
        Some(super::audience(m, "source/*"))
    );
    // Two actions, or two kinds, have no older form.
    let mixed = super::audience_all(&[(m, "source/a"), ("quality:ViewSources", "source/b")]);
    assert_eq!(super::older_audience(&mixed), None);
    let kinds = super::audience_all(&[(m, "source/a"), (m, "dataset/b")]);
    assert_eq!(super::older_audience(&kinds), None);
    assert_eq!(super::older_audience(&super::audience(m, "source/a")), None);
    assert_eq!(super::older_audience(&json!("admin")), None);
    assert_eq!(
        super::older_audience(&json!({"all": [{"action": m, "resource": "x"}]})),
        None
    );
}

use super::*;
use crate::gold_findings::{previous_findings, run_findings};
use quality_rules_sql::Cut;

const CLIENTS: &str = "dataset: clients
source: clients
key: [Doc]
fields:
  Doc: { column: doc, type: text }
  Group: { column: group, type: text, roles: [dimension] }
  Owner: { column: owner, type: text, roles: [dimension, owner] }
";

const OWNERS: &str = "dataset: owners
source: owners
key: [Code]
fields:
  Code: { column: code, type: text }
  Group: { column: group, type: text, roles: [owner_group] }
  Mail: { column: mail, type: text, roles: [owner_email] }
";

fn run(cut: &Cut) -> Run<'_> {
    Run {
        dataset: "clients",
        cut,
        run_id: "r2",
        run_seq: 7,
    }
}

#[test]
fn the_owner_is_its_place_among_the_dimensions() {
    let m = Mapping::parse(CLIENTS).unwrap();
    assert_eq!(owner_field(&m), Some((&"Owner".to_string(), 2)));
    let a = Mapping::parse(OWNERS).unwrap();
    assert_eq!(owner_field(&a), None);
}

#[test]
fn a_dataset_without_an_owner_gets_no_owner_rows() {
    let cut = Cut::parse("2026-10-31").unwrap();
    let r = run(&cut);
    let a = Mapping::parse(OWNERS).unwrap();
    let now = run_findings(&r).unwrap();
    let f = OwnerFindings {
        current: now.relations(),
        previous: None,
    };
    assert!(owner_score(&r, &a, "r2", f).unwrap().is_none());
    assert!(owner_fields(&r, &a, "r2", &[], now.relations())
        .unwrap()
        .is_none());
    assert!(owner_timeline(&r, &a).unwrap().is_none());
    let m = Mapping::parse(CLIENTS).unwrap();
    assert!(owner_groups("s", &m).unwrap().is_none());
}

#[test]
fn the_score_is_the_mean_record_icd_of_the_active_clients() {
    let cut = Cut::parse("2026-10-31").unwrap();
    let r = run(&cut);
    let m = Mapping::parse(CLIENTS).unwrap();
    let now = run_findings(&r).unwrap();
    let before = previous_findings("clients", &Cut::parse("2026-09-30").unwrap()).unwrap();
    let f = OwnerFindings {
        current: now.relations(),
        previous: Some(before.relations()),
    };
    let s = owner_score(&r, &m, "r2", f).unwrap().unwrap().sql;
    assert!(s.contains("COALESCE(element_at(s.g, 2), '') AS owner"));
    assert!(s.contains("avg(s.icd) FILTER (WHERE s.act) AS icd"));
    assert!(s.contains("WHERE s.job_id = 'r2' GROUP BY 1"));
    assert!(s.contains("round(100 * CAST(s.icd AS DECIMAL(38, 18)), 2)"));
    assert!(s.contains("fg.dimension = 'Owner'"), "{s}");
    assert!(s.contains("pg.dimension = 'Owner'"));
    assert!(s.contains("count(*) FILTER (WHERE c.record IS NULL) AS closed"));
    assert!(s.contains("COALESCE(sg.days, sd.days, 30)"));
    assert!(s.contains("dimension = 'Owner' GROUP BY grp"));
    assert!(s.contains("< 80 THEN 'red'"));
    assert!(s.contains("< 95 THEN 'amber' ELSE 'green'"));
    let first = OwnerFindings {
        current: now.relations(),
        previous: None,
    };
    let s = owner_score(&r, &m, "r2", first).unwrap().unwrap().sql;
    assert!(s.contains("CAST(0 AS BIGINT) AS closed WHERE false"));
    assert!(!s.contains('?'));
}

#[test]
fn the_fields_name_each_rule_its_field_and_its_text() {
    let cut = Cut::parse("2026-10-31").unwrap();
    let r = run(&cut);
    let m = Mapping::parse(CLIENTS).unwrap();
    let now = run_findings(&r).unwrap();
    let s = owner_fields(&r, &m, "r2", &[], now.relations())
        .unwrap()
        .unwrap()
        .sql;
    assert!(s.contains("CAST(ARRAY[] AS ARRAY(VARCHAR))"));
    assert!(s.contains("CROSS JOIN UNNEST(s.r) WITH ORDINALITY AS o (v, i)"));
    assert!(s.contains("sum(f.priority) AS priority"));
    assert!(s.contains("FULL JOIN fo ON"));
    assert!(s.contains("WHERE dataset = 'clients' AND cut = DATE '2026-10-31' AND run_id = 'r2'"));
    assert!(s.contains("CAST(NULL AS VARCHAR) AS text WHERE false"));
}

#[test]
fn the_timeline_reads_this_run_and_the_earlier_current_runs() {
    let cut = Cut::parse("2026-10-31").unwrap();
    let m = Mapping::parse(CLIENTS).unwrap();
    let s = owner_timeline(&run(&cut), &m).unwrap().unwrap().sql;
    assert!(s.contains("s.records IS NOT NULL ORDER BY s.cut DESC LIMIT 11"));
    assert!(s.contains("\"chart_owner_score\" WHERE dataset = 'clients' AND cut = DATE"));
}

#[test]
fn the_groups_come_from_the_owners_key_and_group() {
    let a = Mapping::parse(OWNERS).unwrap();
    let s = owner_groups("silver_rel", &a).unwrap().unwrap().sql;
    assert!(s.contains("NULLIF(trim(BOTH ' ' FROM CAST(\"Code\" AS VARCHAR)), '') AS owner"));
    assert!(s.contains("CAST(\"Group\" AS VARCHAR)), '') AS group_code, "));
    assert!(s.ends_with("WHERE a.owner IS NOT NULL GROUP BY a.owner"));
}

#[test]
fn the_directory_writes_its_words_each_language_every_word() {
    let dir = Mapping::parse(
        "dataset: asesores
source: asesores
key: [Code]
owners:
  labels:
    es: { owner: asesor, records: \"cliente's\" }
fields:
  Code: { column: code, type: text }
  Mail: { column: mail, type: text, roles: [owner_email] }
",
    )
    .unwrap();
    let s = owner_labels(&dir).unwrap().sql;
    assert!(s.starts_with("SELECT locale, word, value FROM (VALUES ('es', 'owner', 'asesor'), "));
    assert!(s.contains("('es', 'records', 'cliente''s')"), "{s}");
    assert!(s.contains("('en', 'group', 'group')"), "{s}");
    assert_eq!(s.matches("('").count(), 12);
    let clients = Mapping::parse(
        "dataset: c
source: c
key: [Doc]
fields:
  Doc: { column: doc, type: text }
",
    )
    .unwrap();
    assert!(owner_labels(&clients).is_none());
}

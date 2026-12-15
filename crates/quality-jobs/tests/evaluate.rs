//! An evaluate's bundle (decision 0090, amendment A1, rulings 39, 40, 52
//! and 53): complete statements, the job's user only writing, the report
//! user only reading gold and the pins.

use std::collections::BTreeMap;

use quality::bundle::{Bundle, Expect, PlaceholderType, RunAs};
use quality::mapping::Mapping;
use quality_jobs::{evaluate, CompileError, EvaluateInput, Job};
use quality_rules::check::{compile, Compiled, FieldType, Schema};
use quality_rules::sql::Tables;
use quality_rules_trino::TablePath;

const MAPPING: &str = "dataset: loans
source: loans
fields:
  Doc: { column: doc, type: text, semantic: document, roles: [entity] }
  Type: { column: kind, type: text, roles: [segment, dimension] }
  Phone: { column: phone, type: text, priority: critical }
  Amount: { column: amount, type: number, priority: high, roles: [drift, outlier_amount] }
  Updated: { column: updated, type: date, roles: [updated] }
";

const RULES: &str = "dataset: loans
rules:
  - { id: P1, field: Phone, check: required, severity: blocking, alert: a }
  - { id: D1, field: Phone, check: domain_resolves, alert: a }
  - id: X1
    check: expression
    fails: Updated > :cut AND Type = 'PN'
    dimension: consistency
    severity: minor
    alert: a
";

fn path(ns: &str) -> TablePath {
    TablePath {
        catalog: "lake".into(),
        namespace: ns.into(),
        table: "loans".into(),
    }
}

fn rules() -> Vec<Compiled> {
    let mut schema = Schema::default();
    for (name, t) in [
        ("Doc", FieldType::Text),
        ("Type", FieldType::Text),
        ("Phone", FieldType::Text),
        ("Amount", FieldType::Number),
        ("Updated", FieldType::Date),
    ] {
        schema.fields.insert(name.into(), t);
    }
    let (compiled, problems) = compile(&quality_rules::parse(RULES).unwrap(), &schema);
    assert!(problems.is_empty(), "{problems:?}");
    compiled
}

fn job(cut: Option<&'static str>) -> Job<'static> {
    Job {
        run: "r-9",
        kind: "evaluate",
        dataset: Some("loans"),
        cut,
        attempt: 1,
        run_seq: Some(12),
        catalog_commit: Some("c0ffee"),
    }
}

fn bundle(previous: Option<&str>) -> Result<Bundle, CompileError> {
    let mapping = Mapping::parse(MAPPING).unwrap();
    let rules = rules();
    let types = BTreeMap::from([("amount".to_string(), "decimal(9,2)".to_string())]);
    let input = EvaluateInput {
        mapping: &mapping,
        rules: &rules,
        measures: &[],
        tables: &Tables::new(),
        references: &[],
        silver: Some(path("loans_silver")),
        bronze: path("loans_bronze"),
        load: Some("load-3"),
        across: None,
        previous,
        bronze_types: &types,
        rules_commit: "abc123",
        exact_sort_limit: 100_000,
        at: Default::default(),
        campaigns: &[],
    };
    evaluate(&job(Some("2026-10-31")), &input)
}

fn ids(b: &Bundle) -> Vec<&str> {
    b.statements.iter().map(|s| s.id.as_str()).collect()
}

#[test]
fn the_bundle_undoes_an_attempt_pins_writes_gold_and_flips() {
    let b = bundle(Some("2026-09-30")).unwrap();
    assert!(b.well_formed(), "{:#?}", ids(&b));
    let ids = ids(&b);
    assert_eq!(ids[..2], ["counts_rows", "counts"]);
    let at = |id: &str| ids.iter().position(|i| *i == id).unwrap();
    assert!(at("run_run_summary") < at("scratch_left"));
    assert!(at("scratch_left") < at("silver_snapshot"));
    assert!(at("silver_snapshot") < at("scratch"));
    for t in [
        "rule_results",
        "field_quality",
        "findings",
        "queue_findings",
    ] {
        assert!(at("scratch") < at(t) && at(t) < at("scratch_end"), "{t}");
    }
    assert!(at("finding_groups") < at("queue_findings"));
    assert!(at("scratch_end") < at("flip") && at("flip") < at("older_rule_results"));
    assert_eq!(
        ids[ids.len() - 7..],
        [
            "older_run_summary",
            "index_run_summary",
            "index_rule_results",
            "index_field_quality",
            "index_group_metrics",
            "index_cells",
            "index_queue_findings"
        ]
    );
    let names: Vec<(&str, PlaceholderType)> = b
        .placeholders
        .iter()
        .map(|p| (p.name.as_str(), p.ty))
        .collect();
    assert_eq!(
        names,
        [
            ("started_ms", PlaceholderType::Bigint),
            ("silver_snapshot", PlaceholderType::SnapshotId),
            ("bronze_snapshot", PlaceholderType::SnapshotId),
        ]
    );
    let flip = &b.statements[at("flip")];
    assert!(flip.sql.contains("{{started_ms}}"), "{}", flip.sql);
    let scratch = &b.statements[at("scratch")];
    assert!(scratch.sql.contains(
        "FROM \"lake\".\"loans_silver\".\"loans\" FOR VERSION AS OF {{silver_snapshot}} \
         WHERE cut = DATE '2026-10-31' AND _load = 'load-3'"
    ));
    let fq = &b.statements[at("field_quality")];
    assert!(fq.sql.contains("FOR VERSION AS OF {{bronze_snapshot}}"));
    assert!(
        fq.sql
            .contains("SELECT 'Amount', p.e, p.d, p.s, p.n, false"),
        "bronze's decimal has a shape"
    );
    let findings = &b.statements[at("queue_findings")];
    assert!(findings.sql.contains("cut = DATE '2026-09-30'"));
}

#[test]
fn the_sfc_groups_distribution_and_queues_charts_follow_their_rows() {
    let b = bundle(Some("2026-09-30")).unwrap();
    let ids = ids(&b);
    let at = |id: &str| ids.iter().position(|i| *i == id).unwrap();
    assert!(
        !ids.contains(&"chart_sfc_view"),
        "the SFC's cells are the measures'"
    );
    for (t, after) in [
        ("chart_groups_p_chart", "group_metrics"),
        ("chart_largest_groups", "group_metrics"),
        ("chart_groups_changed", "group_metrics"),
        ("chart_outliers_by_group", "outliers"),
        ("chart_psi_by_decile", "outliers"),
        ("chart_remediation_queues", "queue_findings"),
    ] {
        assert!(
            at(after) < at(t) && at(t) < at("scratch_end"),
            "{t} after {after}"
        );
        assert!(at("flip") < at(&format!("older_{t}")), "{t}");
    }
}

#[test]
fn the_email_domains_chart_counts_the_checked_field_by_domain_only() {
    let b = bundle(Some("2026-09-30")).unwrap();
    let ids = ids(&b);
    let at = |id: &str| ids.iter().position(|i| *i == id).unwrap();
    let t = "chart_email_domains";
    assert!(at("rule_results") < at(t) && at(t) < at("scratch_end"));
    assert!(at("flip") < at(&format!("older_{t}")));
    let s = b.statements.iter().find(|s| s.id == t).unwrap();
    assert!(s.sql.contains("SELECT 'Phone' AS field"), "{}", s.sql);
    assert!(s
        .sql
        .contains("FROM \"lake\".\"quality_ref\".\"email_domains\""));
    assert!(
        !s.sql.contains("SELECT \"Phone\""),
        "only the domain leaves the records"
    );
}

#[test]
fn the_job_user_only_writes_and_the_report_user_reads_only_gold_and_pins() {
    let b = bundle(None).unwrap();
    for s in &b.statements {
        assert!(!s.sql.contains('?'), "nothing bound: {}", s.id);
        match s.run_as {
            RunAs::Job => assert!(
                s.sql.starts_with("INSERT INTO") || s.sql.starts_with("DELETE FROM"),
                "{}: {}",
                s.id,
                s.sql
            ),
            RunAs::Report => {
                assert!(s.sql.starts_with("SELECT "), "{}", s.id);
                assert!(
                    s.sql.contains("\"quality_gold\"") || s.sql.contains("$refs\""),
                    "{}: {}",
                    s.id,
                    s.sql
                );
                if s.id == quality_jobs::INDEX_SUMMARY || !s.id.starts_with("index_") {
                    assert!(matches!(s.expects, Expect::Rows { max_rows: 1, .. }));
                }
            }
        }
        let guarded = s.sql.starts_with("DELETE")
            || (s.id.starts_with("drift_")
                && !s.id.ends_with("_count")
                && !s.id.ends_with("_rows"));
        assert_eq!(s.only_if_rows.is_some(), guarded, "{}", s.id);
    }
}

#[test]
fn each_drift_variable_has_both_methods_behind_their_guards() {
    let b = bundle(None).unwrap();
    let window = b
        .statements
        .iter()
        .find(|s| s.id == "drift_0_window")
        .unwrap();
    assert_eq!(
        window.only_if_rows.as_ref().unwrap().after,
        "drift_0_window_rows"
    );
    assert!(b.statements.iter().any(|s| s.id == "drift_0_bracket"));
    let guard = b
        .statements
        .iter()
        .find(|s| s.id == "drift_0_window_count")
        .unwrap();
    assert!(guard.sql.contains("job_counts"));
    assert!(guard.sql.contains("<= 100000"));
}

#[test]
fn a_missing_or_bad_cut_is_refused() {
    let mapping = Mapping::parse(MAPPING).unwrap();
    let types = BTreeMap::new();
    let input = EvaluateInput {
        mapping: &mapping,
        rules: &[],
        measures: &[],
        tables: &Tables::new(),
        references: &[],
        silver: Some(path("loans_silver")),
        bronze: path("loans_bronze"),
        load: None,
        across: None,
        previous: Some("2026-02-30"),
        bronze_types: &types,
        rules_commit: "abc",
        exact_sort_limit: 10,
        at: Default::default(),
        campaigns: &[],
    };
    assert_eq!(
        evaluate(&job(None), &input),
        Err(CompileError::Incomplete("cut"))
    );
    assert!(matches!(
        evaluate(&job(Some("2026-10-31")), &input),
        Err(CompileError::Statement(_))
    ));
}

/// Ruling 61: a referenced dataset's silver is pinned by its own
/// placeholder at the same cut and the rule reads that, not its path.
#[test]
fn a_reference_is_read_pinned_at_the_cut() {
    use quality_jobs::ReferencePin;
    use quality_rules::sql::Table;
    let yaml = "dataset: loans\nreferences:\n  o: { dataset: offices, key: Code }\nrules:\n  \
                - { id: O1, check: expression, dimension: validity, severity: minor, alert: a, \
                fails: \"NOT in_reference(Type, 'o.Code')\" }\n";
    let mapping = Mapping::parse(MAPPING).unwrap();
    let (rules, problems) = compile(&quality_rules::parse(yaml).unwrap(), &mapping.schema());
    assert!(problems.is_empty(), "{problems:?}");
    let tables = Tables::from([(
        "o".to_string(),
        Table {
            path: vec!["offices".into()],
            filter: None,
            pinned: None,
        },
    )]);
    let types = BTreeMap::new();
    let references = [ReferencePin {
        name: "o",
        silver: path("offices_silver"),
        load: Some("load-9"),
        across: None,
    }];
    let input = EvaluateInput {
        mapping: &mapping,
        rules: &rules,
        measures: &[],
        tables: &tables,
        references: &references,
        silver: Some(path("loans_silver")),
        bronze: path("loans_bronze"),
        load: None,
        across: None,
        previous: None,
        bronze_types: &types,
        rules_commit: "abc",
        exact_sort_limit: 10,
        at: Default::default(),
        campaigns: &[],
    };
    let b = evaluate(&job(Some("2026-10-31")), &input).unwrap();
    assert!(b.well_formed());
    assert!(b.placeholders.iter().any(|p| p.name == "ref_0_snapshot"));
    let scratch = b.statements.iter().find(|s| s.id == "scratch").unwrap();
    assert!(scratch.sql.contains(
        "FROM (SELECT * FROM \"lake\".\"offices_silver\".\"loans\" FOR VERSION AS OF {{ref_0_snapshot}} \
         WHERE cut = DATE '2026-10-31' AND _load = 'load-9') WHERE \"Code\" IS NOT NULL"
    ), "{}", scratch.sql);
    let mut unknown = references.to_vec();
    unknown[0].name = "x";
    let input = EvaluateInput {
        references: &unknown,
        ..input
    };
    assert_eq!(
        evaluate(&job(Some("2026-10-31")), &input),
        Err(CompileError::Incomplete("reference"))
    );
}

/// Step 22's backfill: an evaluation pinned to a cut's recorded silver
/// snapshot reads it as it was, with no `$refs` read for it.
#[test]
fn a_backfill_reads_the_recorded_silver_snapshot() {
    use quality_jobs::AtSnapshots;
    let mapping = Mapping::parse(MAPPING).unwrap();
    let rules = rules();
    let types = BTreeMap::new();
    let input = EvaluateInput {
        mapping: &mapping,
        rules: &rules,
        measures: &[],
        tables: &Tables::new(),
        references: &[],
        silver: Some(path("loans_silver")),
        bronze: path("loans_bronze"),
        load: None,
        across: None,
        previous: None,
        bronze_types: &types,
        rules_commit: "abc",
        exact_sort_limit: 10,
        at: AtSnapshots {
            silver: Some(4242),
            bronze: None,
        },
        campaigns: &[],
    };
    let b = evaluate(&job(Some("2026-10-31")), &input).unwrap();
    assert!(b.well_formed());
    assert!(!b.statements.iter().any(|s| s.id == "silver_snapshot"));
    assert!(b.statements.iter().any(|s| s.id == "bronze_snapshot"));
    let scratch = b.statements.iter().find(|s| s.id == "scratch").unwrap();
    assert!(scratch
        .sql
        .contains("\"lake\".\"loans_silver\".\"loans\" FOR VERSION AS OF 4242 WHERE cut = DATE '2026-10-31' AND _load IS NULL"));
}

/// A dataset without silver (decision 0061, point 2) is evaluated from its
/// pinned bronze cut, typed through the mapping: no silver is pinned.
#[test]
fn a_dataset_without_silver_is_evaluated_from_bronze() {
    let mapping = Mapping::parse(MAPPING).unwrap();
    let rules = rules();
    let types = BTreeMap::from([("phone".to_string(), "bigint".to_string())]);
    let input = EvaluateInput {
        mapping: &mapping,
        rules: &rules,
        measures: &[],
        tables: &Tables::new(),
        references: &[],
        silver: None,
        bronze: path("loans_bronze"),
        load: Some("load-3"),
        across: None,
        previous: None,
        bronze_types: &types,
        rules_commit: "abc",
        exact_sort_limit: 10,
        at: Default::default(),
        campaigns: &[],
    };
    let b = evaluate(&job(Some("2026-10-31")), &input).unwrap();
    assert!(b.well_formed(), "{:#?}", ids(&b));
    assert!(!b.statements.iter().any(|s| s.id == "silver_snapshot"));
    assert!(b.statements.iter().all(|s| !s.sql.contains("_silver")));
    let scratch = b.statements.iter().find(|s| s.id == "scratch").unwrap();
    assert!(scratch
        .sql
        .contains("TRY_CAST(\"amount\" AS DOUBLE) AS \"Amount\""));
    assert!(scratch
        .sql
        .contains("regexp_replace(CAST(\"phone\" AS VARCHAR), '\\.0$', '') AS \"Phone\""));
    assert!(scratch.sql.contains(
        "\"lake\".\"loans_bronze\".\"loans\" FOR VERSION AS OF {{bronze_snapshot}} \
         WHERE cut = DATE '2026-10-31' AND _load = 'load-3') b"
    ));
}

/// Decision 0095: the measures' rows go into gold before the flip, and
/// the older runs' delete and an attempt's undo cover their table.
#[test]
fn the_measures_rows_are_written_before_the_flip() {
    use quality_rules::check::compile_measures;
    // Phone says whether a record is active: the measures count those
    // records apart (decision 0104).
    let active = MAPPING.replace(
        "priority: critical }",
        "priority: critical, roles: [active], active_values: [A] }",
    );
    let mapping = Mapping::parse(&active).unwrap();
    let globals =
        "dataset: loans\nmeasures:\n  completeness: [Doc, Phone]\n  uniqueness:\n    Doc: {}\n";
    let (measures, problems) =
        compile_measures(&quality_rules::parse(globals).unwrap(), &mapping.schema());
    assert!(problems.is_empty(), "{problems:?}");
    let rules = rules();
    let types = BTreeMap::new();
    let input = EvaluateInput {
        mapping: &mapping,
        rules: &rules,
        measures: &measures,
        tables: &Tables::new(),
        references: &[],
        silver: Some(path("loans_silver")),
        bronze: path("loans_bronze"),
        load: None,
        across: None,
        previous: None,
        bronze_types: &types,
        rules_commit: "abc",
        exact_sort_limit: 10,
        at: Default::default(),
        campaigns: &[],
    };
    let b = evaluate(&job(Some("2026-10-31")), &input).unwrap();
    assert!(b.well_formed());
    let ids = ids(&b);
    let at = |id: &str| ids.iter().position(|i| *i == id).unwrap();
    assert!(at("silver_snapshot") < at("dimension_values"));
    assert!(at("dimension_values") < at("dimension_values_2"));
    assert!(at("dimension_values_2") < at("flip"));
    assert!(at("run_dimension_values") < at("silver_snapshot"));
    assert!(at("flip") < at("older_dimension_values"));
    // The chart tables last, over the rows written before them, while the
    // scratch rows the trend's IGCD may read are still there.
    assert!(at("dimension_values_2") < at("dataset_charts"));
    assert!(at("dataset_charts") < at("chart_dimensions_by_field"));
    assert!(at("chart_dimensions_by_cut") < at("flip"));
    assert!(at("flip") < at("older_chart_dimensions_by_cut"));
    // The SFC's cells (decision 0104) over the same rows.
    assert!(at("dataset_charts") < at("chart_sfc_view"));
    assert!(at("chart_sfc_view") < at("scratch_end"));
    assert!(at("flip") < at("older_chart_sfc_view"));
    for t in [
        "chart_trend_by_cut",
        "chart_conformity_by_rule",
        "chart_failures_by_dimension",
        "chart_failures_by_field",
        "chart_lowest_icd",
        "chart_profiling",
    ] {
        assert!(
            at("field_quality") < at(t) && at(t) < at("scratch_end"),
            "{t}"
        );
        assert!(at("flip") < at(&format!("older_{t}")), "{t}");
    }
    let rows = b
        .statements
        .iter()
        .find(|s| s.id == "dimension_values")
        .unwrap();
    assert!(rows
        .sql
        .starts_with("INSERT INTO \"lake\".\"quality_gold\".\"dimension_values\""));
    assert!(rows.sql.contains("FOR VERSION AS OF {{silver_snapshot}}"));
    assert!(rows.sql.contains("AS \"__act\""), "{}", rows.sql);
    assert!(rows.sql.contains("CASE WHEN u.n_active = 0 THEN NULL"));
}

fn plain_ids_have(id: &str) -> bool {
    ids(&bundle(Some("2026-09-30")).unwrap()).contains(&id)
}

#[test]
fn an_advisor_field_writes_the_advisors_charts_after_the_findings() {
    let plain = ids(&bundle(Some("2026-09-30")).unwrap())
        .iter()
        .any(|i| i.starts_with("chart_advisor"));
    assert!(!plain, "no advisor, no advisor rows");
    let yaml = MAPPING.replace("[segment, dimension]", "[segment, dimension, advisor]");
    let mapping = Mapping::parse(&yaml).unwrap();
    let rules = rules();
    let types = BTreeMap::new();
    let input = EvaluateInput {
        mapping: &mapping,
        rules: &rules,
        measures: &[],
        tables: &Tables::new(),
        references: &[],
        silver: Some(path("loans_silver")),
        bronze: path("loans_bronze"),
        load: Some("load-3"),
        across: None,
        previous: Some("2026-09-30"),
        bronze_types: &types,
        rules_commit: "abc123",
        exact_sort_limit: 100_000,
        at: Default::default(),
        campaigns: &[],
    };
    let b = evaluate(&job(Some("2026-10-31")), &input).unwrap();
    assert!(b.well_formed());
    let ids = ids(&b);
    let at = |id: &str| ids.iter().position(|i| *i == id).unwrap();
    assert!(at("finding_groups") < at("chart_advisor_score"));
    assert!(at("chart_advisor_score") < at("chart_advisor_fields"));
    assert!(at("chart_advisor_fields") < at("chart_advisor_timeline"));
    assert!(at("chart_advisor_timeline") < at("chart_advisor_records"));
    assert!(at("chart_advisor_records") < at("scratch_end"));
    // The records of earlier cuts go after the flip: the newest cut's only.
    assert!(at("flip") < at("earlier_chart_advisor_records"));
    let records = &b.statements[at("chart_advisor_records")];
    assert!(
        records.sql.contains("loans_silver"),
        "read from the cut's silver"
    );
    assert!(
        !plain_ids_have("earlier_chart_advisor_records"),
        "no advisor, no records to replace"
    );
    assert!(
        !ids.contains(&"chart_advisor_offices"),
        "not the advisors' dataset"
    );
    let score = &b.statements[at("chart_advisor_score")];
    assert!(
        score.sql.contains("cut = DATE '2026-09-30'"),
        "closed against the previous cut"
    );
    assert!(!ids.iter().any(|i| i.starts_with("campaign_progress")));

    // With a running campaign: its rows after the score, read back for
    // the core as the report user (aggregates, like the index's rows).
    let campaigns = [quality_rules_trino::CampaignScope {
        id: "6f1c1b0e-6a7e-4d1e-9a1a-0c0b5b0f2a11".into(),
        name: "Diciembre".into(),
        goal: "close_percent".into(),
        target: 50.0,
        starts_on: "2026-10-01".into(),
        rules: vec!["R-1".into()],
        advisors: None,
    }];
    let input = EvaluateInput {
        campaigns: &campaigns,
        ..input
    };
    let b = evaluate(&job(Some("2026-10-31")), &input).unwrap();
    assert!(b.well_formed());
    let ids: Vec<&str> = b.statements.iter().map(|s| s.id.as_str()).collect();
    let at = |id: &str| ids.iter().position(|i| *i == id).unwrap();
    assert!(at("chart_advisor_score") < at("campaign_progress_0"));
    assert!(at("campaign_progress_0") < at("campaign_progress"));
    assert!(at("campaign_progress") < at("scratch_end"));
    let read = &b.statements[at("campaign_progress")];
    assert_eq!(read.run_as, quality::bundle::RunAs::Report);
    assert!(matches!(
        &read.expects,
        quality::bundle::Expect::Rows { columns, max_rows: 100_000 } if columns.len() == 8
    ));
}

#[test]
fn the_advisors_dataset_evaluate_reads_no_directory() {
    let yaml = "dataset: advisors
source: advisors
key: [Code]
fields:
  Code: { column: code, type: text }
  State: { column: state, type: text, roles: [active], active_values: [ACTIVE] }
  Office: { column: office, type: text, roles: [advisor_office] }
  Mail: { column: mail, type: text, roles: [advisor_email] }
";
    let mapping = Mapping::parse(yaml).unwrap();
    let types = BTreeMap::new();
    let input = EvaluateInput {
        mapping: &mapping,
        rules: &[],
        measures: &[],
        tables: &Tables::new(),
        references: &[],
        silver: Some(path("advisors_silver")),
        bronze: path("advisors_bronze"),
        load: Some("load-3"),
        across: None,
        previous: None,
        bronze_types: &types,
        rules_commit: "abc123",
        exact_sort_limit: 100_000,
        at: Default::default(),
        campaigns: &[],
    };
    let b = evaluate(&job(Some("2026-10-31")), &input).unwrap();
    assert!(b.well_formed());
    // Its directory is read by the `directory` step (decision 0098,
    // ruling 8), never by the evaluate: no values read of the rules user.
    assert!(!b
        .statements
        .iter()
        .any(|s| s.id.starts_with("advisor_directory") || s.expects.is_values()));
    assert!(ids(&b).contains(&"chart_advisor_offices"));
}

/// Many rules split the rules' counts and the findings into statements of
/// consecutive rules, written in order, the findings after the scratch
/// rows and before their groups; an earlier attempt's rows are deleted
/// once, by run.
#[test]
fn many_rules_write_their_counts_and_findings_in_parts() {
    let mut m = String::from(
        "dataset: loans\nsource: loans\nfields:\n  \
         Doc: { column: doc, type: text, roles: [entity, dimension] }\n",
    );
    let mut schema = Schema::default();
    schema.fields.insert("Doc".into(), FieldType::Text);
    let mut y = String::from("dataset: loans\nrules:\n");
    for f in 0..100 {
        m.push_str(&format!("  F{f:02}: {{ column: c{f:02}, type: text }}\n"));
        schema.fields.insert(format!("F{f:02}"), FieldType::Text);
    }
    for i in 0..300 {
        y.push_str(&format!(
            "  - {{ id: R{i}, field: F{:02}, check: required, alert: a }}\n",
            i % 100
        ));
    }
    let mapping = Mapping::parse(&m).unwrap();
    let (rules, problems) = compile(&quality_rules::parse(&y).unwrap(), &schema);
    assert!(problems.is_empty(), "{problems:?}");
    let types = BTreeMap::new();
    let input = EvaluateInput {
        mapping: &mapping,
        rules: &rules,
        measures: &[],
        tables: &Tables::new(),
        references: &[],
        silver: Some(path("loans_silver")),
        bronze: path("loans_bronze"),
        load: Some("load-3"),
        across: None,
        previous: Some("2026-09-30"),
        bronze_types: &types,
        rules_commit: "abc123",
        exact_sort_limit: 100_000,
        at: Default::default(),
        campaigns: &[],
    };
    let b = evaluate(&job(Some("2026-10-31")), &input).unwrap();
    assert!(b.well_formed(), "{:#?}", ids(&b));
    let ids = ids(&b);
    let at = |id: &str| ids.iter().position(|i| *i == id).unwrap();
    let parts = 300_usize.div_ceil(quality_rules_trino::FINDINGS_TERMS_PER_STATEMENT);
    assert!(parts > 1);
    let names: Vec<String> = (1..=parts)
        .map(|n| match n {
            1 => "findings".to_string(),
            n => format!("findings_{n}"),
        })
        .collect();
    assert!(!ids.contains(&format!("findings_{}", parts + 1).as_str()));
    let mut last = at("scratch");
    for name in &names {
        assert!(last < at(name), "{name}");
        last = at(name);
        let s = &b.statements[last];
        assert!(s.sql.starts_with("INSERT INTO "), "{name}");
        assert!(s.sql.contains("UNNEST(slice(s.r, "), "{name}");
        assert!(s.sql.contains("cut = DATE '2026-09-30'"), "{name}");
    }
    assert!(last < at("finding_groups"));
    assert!(at("run_findings") < at("scratch"));
    assert_eq!(ids.iter().filter(|i| **i == "run_findings").count(), 1);
    assert_eq!(at("rule_results") + 1, at("rule_results_2"));
    assert!(!ids.contains(&"rule_results_3"), "300 rules, 200 a part");
    assert!(at("scratch") < at("rule_results") && at("rule_results_2") < at("findings"));
    assert!(at("run_rule_results") < at("rule_results"));
}

/// For each statement, the statements that have ended before it starts:
/// every earlier one for a statement without `needs`, else those before
/// its last barrier (and the barrier) and what it needs, with theirs.
fn ended_before(b: &Bundle) -> Vec<std::collections::BTreeSet<usize>> {
    let at = |id: &str| b.statements.iter().position(|s| s.id == id).unwrap();
    let mut out: Vec<std::collections::BTreeSet<usize>> = Vec::new();
    for (j, s) in b.statements.iter().enumerate() {
        let mut set = std::collections::BTreeSet::new();
        match &s.needs {
            None => set.extend(0..j),
            Some(needs) => {
                if let Some(bar) = b.statements[..j].iter().rposition(|s| s.needs.is_none()) {
                    set.extend(0..=bar);
                }
                for n in needs {
                    let i = at(n);
                    set.insert(i);
                    set.extend(out[i].iter().copied());
                }
            }
        }
        out.push(set);
    }
    out
}

/// The gold or scratch table `sql` writes, as `"schema"."table"`.
fn written(sql: &str) -> Option<String> {
    let rest = sql
        .strip_prefix("INSERT INTO ")
        .or_else(|| sql.strip_prefix("DELETE FROM "))?;
    let name = rest.split_whitespace().next()?;
    Some(name.split_once('.')?.1.to_string())
}

#[test]
fn a_statement_starts_after_every_earlier_one_it_depends_on() {
    for b in [bundle(Some("2026-09-30")).unwrap(), bundle(None).unwrap()] {
        assert!(b.well_formed(), "{:#?}", ids(&b));
        let before = ended_before(&b);
        let at = |id: &str| ids(&b).iter().position(|i| *i == id).unwrap();
        for (j, s) in b.statements.iter().enumerate() {
            for (i, e) in b.statements[..j].iter().enumerate() {
                let Some(t) = written(&e.sql) else { continue };
                // Two inserts into one table need no order.
                let both_insert = s.sql.starts_with("INSERT INTO ")
                    && e.sql.starts_with("INSERT INTO ")
                    && written(&s.sql).as_deref() == Some(t.as_str());
                let body = s.sql.split_once(&t).map_or(s.sql.as_str(), |(_, r)| r);
                let touches =
                    if s.sql.starts_with("INSERT INTO ") || s.sql.starts_with("DELETE FROM ") {
                        written(&s.sql).as_deref() == Some(t.as_str()) || body.contains(&t)
                    } else {
                        s.sql.contains(&t)
                    };
                let keyed = t.ends_with("\"job_counts\"")
                    && e.sql.starts_with("INSERT INTO ")
                    && s.sql.contains(" AND step = ");
                if touches && !both_insert && !keyed {
                    assert!(
                        before[j].contains(&i),
                        "{} starts before {} ended",
                        s.id,
                        e.id
                    );
                }
            }
        }
        // The flip waits for everything; the older rows' deletes for it.
        let flip = at("flip");
        assert!(b.statements[flip].needs.is_none());
        assert_eq!(before[flip].len(), flip);
        assert!(before[at("older_rule_results")].contains(&flip));
        assert!(b.statements[at("rule_results")].needs.is_some());
        assert!(before[at("scratch")].contains(&at("silver_snapshot")));
        // The bundle's stretches: how many statements wait in line.
        let mut depth = vec![0usize; b.statements.len()];
        for j in 0..b.statements.len() {
            depth[j] = 1 + before[j].iter().map(|i| depth[*i]).max().unwrap_or(0);
        }
        let longest = depth.iter().max().copied().unwrap_or(0);
        eprintln!(
            "{} statements, {longest} in the longest line",
            b.statements.len()
        );
        assert!(
            longest * 2 < b.statements.len(),
            "{longest} of {}",
            b.statements.len()
        );
    }
}

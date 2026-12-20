//! The job users' neutral grants (decision 0090, point 7.2).

use quality::job_grants::{job_grants, DatasetJobs, Grant};
use serde_json::{json, Value};

fn loans() -> DatasetJobs {
    DatasetJobs {
        dataset: "loans".into(),
        sources: vec!["crm".into()],
        references: vec!["branches".into(), "loans".into()],
        table: None,
        directory: false,
    }
}

fn of<'a>(grants: &'a [Grant], subject: &str) -> Vec<&'a Grant> {
    grants.iter().filter(|g| g.subject == subject).collect()
}

#[test]
fn a_rules_job_reads_its_layers_and_references_and_writes_its_gold_rows() {
    let g = job_grants(&[loans()]);
    let rules: Vec<Value> = of(&g, "job_rules_loans")
        .into_iter()
        .map(|g| serde_json::to_value(g).unwrap())
        .collect();
    let rows = json!({"column": "dataset", "in": ["loans"]});
    assert_eq!(
        rules,
        [
            json!({"subject": "job_rules_loans", "namespace": "branches_bronze", "tables": ["*"], "privileges": ["SELECT"]}),
            json!({"subject": "job_rules_loans", "namespace": "branches_silver", "tables": ["*"], "privileges": ["SELECT"]}),
            json!({"subject": "job_rules_loans", "namespace": "loans_bronze", "tables": ["*"], "privileges": ["SELECT"]}),
            json!({"subject": "job_rules_loans", "namespace": "loans_silver", "tables": ["*"], "privileges": ["SELECT"]}),
            json!({"subject": "job_rules_loans", "namespace": "quality_gold", "tables": ["*"],
                   "privileges": ["SELECT", "INSERT", "DELETE"], "rows": rows}),
            json!({"subject": "job_rules_loans", "namespace": "quality_scratch", "tables": ["record_icd"],
                   "privileges": ["SELECT", "INSERT", "DELETE"], "rows": rows}),
            json!({"subject": "job_rules_loans", "namespace": "quality_secrets", "tables": ["findings_key"],
                   "privileges": ["SELECT"]}),
            json!({"subject": "job_rules_loans", "namespace": "quality_ref", "tables": ["email_domains"],
                   "privileges": ["SELECT"]}),
        ]
    );
}

#[test]
fn each_kind_gets_only_its_own_places() {
    let g = job_grants(&[loans()]);
    let extract = of(&g, "job_extract_loans");
    let privileges = |ns: &str| {
        serde_json::to_value(
            &extract
                .iter()
                .find(|g| g.namespace == ns)
                .unwrap()
                .privileges,
        )
        .unwrap()
    };
    // Ruling 67: its own bronze's DELETE, and gold's job_counts by dataset;
    // its derive replaces silver's rows of the cut's load the same way.
    assert_eq!(
        privileges("loans_bronze"),
        json!(["SELECT", "INSERT", "DELETE"])
    );
    assert_eq!(
        privileges("loans_silver"),
        json!(["SELECT", "INSERT", "DELETE"])
    );
    let counts = extract
        .iter()
        .find(|g| g.namespace == "quality_gold")
        .unwrap();
    assert_eq!(counts.tables, ["job_counts"]);
    assert!(counts.rows.is_some());
    let report = of(&g, "job_report_loans");
    assert_eq!(report.len(), 1);
    assert_eq!(report[0].namespace, "quality_gold");
    assert!(report[0].rows.is_some());
    let places = |s| -> Vec<String> { of(&g, s).iter().map(|g| g.namespace.clone()).collect() };
    assert_eq!(
        places("job_extract_loans"),
        ["src_crm.*", "loans_bronze", "loans_silver", "quality_gold"]
    );
    // And its references' silver, read pinned by a test (ruling 105).
    assert_eq!(
        places("job_sample_loans"),
        [
            "loans_bronze",
            "loans_silver",
            "branches_silver",
            "quality_ref"
        ]
    );
    assert_eq!(
        places("job_maint_loans"),
        ["loans_bronze", "loans_silver", "quality_scratch"]
    );
    assert_eq!(places("job_source_crm"), ["src_crm.*"]);
    let gold = of(&g, "job_maint_gold");
    assert_eq!((gold.len(), gold[0].rows.is_none()), (1, true));
    // People never get a grant here, and nothing touches another dataset's
    // gold rows.
    assert!(g.iter().all(|g| g.subject.starts_with("job_")));
    assert!(g
        .iter()
        .filter_map(|g| g.rows.as_ref())
        .all(|r| r.values == ["loans"]));
}

#[test]
fn a_name_the_merge_would_refuse_gets_no_grant() {
    let bad = DatasetJobs {
        dataset: "Loans-2".into(),
        sources: vec!["crm".into()],
        references: vec![],
        table: None,
        directory: false,
    };
    let odd = DatasetJobs {
        dataset: "savings".into(),
        sources: vec!["c.rm".into()],
        references: vec!["x'y".into()],
        table: None,
        directory: false,
    };
    let g = job_grants(&[bad, odd]);
    assert!(g.iter().all(|g| !g.subject.contains("Loans")));
    assert!(g
        .iter()
        .all(|g| !g.namespace.contains("c.rm") && !g.namespace.contains('\'')));
    assert!(of(&g, "job_source_crm").is_empty());
    assert_eq!(of(&g, "job_rules_savings").len(), 6);
}

#[test]
fn the_report_user_reads_its_tables_refs_by_exact_name() {
    let mut d = loans();
    d.table = Some("loans_extract".into());
    let g = job_grants(&[d.clone()]);
    let refs: Vec<Value> = of(&g, "job_report_loans")
        .into_iter()
        .filter(|g| g.namespace != "quality_gold")
        .map(|g| serde_json::to_value(g).unwrap())
        .collect();
    assert_eq!(
        refs,
        [
            json!({"subject": "job_report_loans", "namespace": "loans_bronze",
                   "tables": ["loans_extract$refs"], "privileges": ["SELECT"]}),
            json!({"subject": "job_report_loans", "namespace": "loans_silver",
                   "tables": ["loans_extract$refs"], "privileges": ["SELECT"]}),
        ]
    );
    d.table = Some("x$snapshots".into());
    let g = job_grants(&[d]);
    assert!(g.iter().all(|g| g.tables.iter().all(|t| !t.contains('$'))));
}

/// Ruling 61: the report user also reads its references' `$refs`, by the
/// referenced dataset's own table, to pin them; a reference with no known
/// table, or the dataset itself, adds nothing.
#[test]
fn the_report_user_reads_its_references_refs() {
    let mut d = loans();
    d.table = Some("loans_extract".into());
    let branches = DatasetJobs {
        dataset: "branches".into(),
        sources: vec![],
        references: vec![],
        table: Some("groups".into()),
        directory: false,
    };
    let g = job_grants(&[d.clone(), branches]);
    let refs: Vec<(String, Vec<String>)> = of(&g, "job_report_loans")
        .into_iter()
        .filter(|g| g.namespace != "quality_gold")
        .map(|g| (g.namespace.clone(), g.tables.clone()))
        .collect();
    assert_eq!(
        refs,
        [
            ("loans_bronze".into(), vec!["loans_extract$refs".into()]),
            ("loans_silver".into(), vec!["loans_extract$refs".into()]),
            ("branches_bronze".into(), vec!["groups$refs".into()]),
            ("branches_silver".into(), vec!["groups$refs".into()]),
        ]
    );
    let alone = job_grants(&[d]);
    assert_eq!(
        of(&alone, "job_report_loans")
            .iter()
            .filter(|g| g.namespace.starts_with("branches"))
            .count(),
        0
    );
}

#[test]
fn a_domains_job_reads_its_layers_and_writes_the_checked_domains_only() {
    let g = job_grants(&[loans()]);
    let domains: Vec<Value> = of(&g, "job_domains_loans")
        .into_iter()
        .map(|g| serde_json::to_value(g).unwrap())
        .collect();
    assert_eq!(
        domains,
        [
            json!({"subject": "job_domains_loans", "namespace": "loans_bronze", "tables": ["*"], "privileges": ["SELECT"]}),
            json!({"subject": "job_domains_loans", "namespace": "loans_silver", "tables": ["*"], "privileges": ["SELECT"]}),
            json!({"subject": "job_domains_loans", "namespace": "quality_ref", "tables": ["email_domains"],
                   "privileges": ["SELECT", "INSERT", "DELETE"]}),
        ]
    );
}

/// Decision 0098, ruling 8: the owners' directory is read by a step of
/// its own, as `job_directory_<dataset>`, whose SELECT the engine's
/// resource groups let run (a rules user's do not): it reads the
/// directory's table in both layers, and only there; no other dataset
/// gets that user.
#[test]
fn the_directory_steps_user_reads_its_table_and_no_other_dataset_has_one() {
    let owners = DatasetJobs {
        dataset: "owners".into(),
        sources: vec![],
        references: vec![],
        table: Some("staff".into()),
        directory: true,
    };
    let mut clients = loans();
    clients.table = Some("loans_extract".into());
    let g = job_grants(&[owners, clients]);
    let reads: Vec<(String, Vec<String>)> = of(&g, "job_directory_owners")
        .into_iter()
        .map(|g| (g.namespace.clone(), g.tables.clone()))
        .collect();
    assert_eq!(
        reads,
        [
            ("owners_bronze".into(), vec!["staff".into()]),
            ("owners_silver".into(), vec!["staff".into()]),
        ]
    );
    assert!(of(&g, "job_directory_loans").is_empty());
}

use super::*;
use crate::gold_findings::run_findings;
use quality_rules_sql::Cut;

const CLIENTS: &str = "dataset: clients
source: clients
key: [Doc]
fields:
  Doc: { column: doc, type: text }
  Owner: { column: owner, type: text, roles: [dimension, owner] }
";

fn scope() -> CampaignScope {
    CampaignScope {
        id: "c1".into(),
        name: "Diciembre".into(),
        goal: "close_percent".into(),
        target: 50.0,
        starts_on: "2026-12-01".into(),
        rules: vec!["R-1".into(), "R-2".into()],
        owners: Some(vec!["5001".into()]),
    }
}

fn run(cut: &Cut) -> Run<'_> {
    Run {
        dataset: "clients",
        cut,
        run_id: "r2",
        run_seq: 7,
    }
}

#[test]
fn a_campaign_counts_its_rules_findings_from_its_start_per_owner() {
    let cut = Cut::parse("2026-12-31").unwrap();
    let r = run(&cut);
    let m = Mapping::parse(CLIENTS).unwrap();
    let now = run_findings(&r).unwrap();
    let sql = campaign_progress(&r, &m, &scope(), now.relations())
        .unwrap()
        .unwrap()
        .sql;
    // The baseline: the newest evaluated cut on or before the start, else
    // the first; this run is one of the candidates.
    assert!(
        sql.contains("UNION ALL SELECT DATE '2026-12-31', 'r2'"),
        "{sql}"
    );
    assert!(sql.contains("WHERE cut <= DATE '2026-12-01'"), "{sql}");
    assert!(sql.contains("(SELECT min(cut) FROM k)"));
    // Only its rules, its owners, and the owner's dimension.
    assert_eq!(sql.matches("f.rule IN ('R-1', 'R-2')").count(), 2);
    assert!(sql.contains("WHERE a.owner IN ('5001')"));
    assert!(sql.contains("g.dimension = 'Owner'"));
    assert!(sql.contains("SELECT 'c1', 'Diciembre', a.owner, 'close_percent', DOUBLE '50'"));
    assert!(sql.contains("\"chart_owner_score\" WHERE dataset = 'clients'"));
}

#[test]
fn no_owner_field_or_no_owner_no_rows_and_no_rule_counts_none() {
    let cut = Cut::parse("2026-12-31").unwrap();
    let r = run(&cut);
    let now = run_findings(&r).unwrap();
    let plain = Mapping::parse(
        "dataset: clients\nsource: clients\nkey: [Doc]\nfields:\n  Doc: { column: doc, type: text }\n",
    )
    .unwrap();
    assert!(campaign_progress(&r, &plain, &scope(), now.relations())
        .unwrap()
        .is_none());
    let m = Mapping::parse(CLIENTS).unwrap();
    let nobody = CampaignScope {
        owners: Some(vec![]),
        ..scope()
    };
    assert!(campaign_progress(&r, &m, &nobody, now.relations())
        .unwrap()
        .is_none());
    let everyone = CampaignScope {
        owners: None,
        rules: vec![],
        ..scope()
    };
    let sql = campaign_progress(&r, &m, &everyone, now.relations())
        .unwrap()
        .unwrap()
        .sql;
    assert!(sql.ends_with("WHERE true"));
    assert_eq!(sql.matches("WHERE false").count(), 1, "the start's");
    assert!(sql.contains("WHERE f.dataset = 'clients' AND false"));
    let read = campaign_progress_read(&r).unwrap().sql;
    assert!(read.starts_with("SELECT campaign, owner, clients, icd, open_at_start"));
}

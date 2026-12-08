use super::*;
use crate::gold_findings::run_findings;
use quality_rules_sql::Cut;

const CLIENTS: &str = "dataset: clients
source: clients
key: [Doc]
fields:
  Kind: { column: kind, type: text, roles: [document_type] }
  Doc: { column: doc, type: text, semantic: document, roles: [document_number] }
  Surname: { column: surname, type: text, roles: [display_name] }
  Given: { column: given, type: text, roles: [display_name] }
  Income: { column: income, type: number }
  Updated: { column: updated, type: date, roles: [updated] }
  Advisor: { column: advisor, type: text, roles: [dimension, advisor] }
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
fn a_dataset_without_an_advisor_gets_no_records() {
    let cut = Cut::parse("2026-10-31").unwrap();
    let r = run(&cut);
    let yaml = CLIENTS.replace("roles: [dimension, advisor]", "roles: [dimension]");
    let m = Mapping::parse(&yaml).unwrap();
    let now = run_findings(&r).unwrap();
    assert!(advisor_records(&r, "s", &m, now.relations())
        .unwrap()
        .is_none());
}

#[test]
fn each_failing_record_carries_who_it_is_and_its_values() {
    let cut = Cut::parse("2026-10-31").unwrap();
    let r = run(&cut);
    let m = Mapping::parse(CLIENTS).unwrap();
    let now = run_findings(&r).unwrap();
    let sql = advisor_records(&r, "(SELECT * FROM silver)", &m, now.relations())
        .unwrap()
        .unwrap()
        .sql;
    // Joined to the run's findings by the record's keyed hash, the
    // advisor from its dimension's group.
    assert!(sql.contains("hmac_sha256"), "{sql}");
    assert!(sql.contains(FINDINGS_KEY), "{sql}");
    assert!(sql.contains("fg.dimension = 'Advisor'"), "{sql}");
    assert!(
        sql.contains("WHERE record IN (SELECT record FROM f)"),
        "{sql}"
    );
    // The name's fields in the order the mapping writes them.
    let surname = sql.find("\"Surname\"");
    let given = sql.find("\"Given\"");
    assert!(surname.unwrap() < given.unwrap(), "{sql}");
    assert!(sql.contains("array_join(filter(ARRAY["), "{sql}");
    assert!(sql.contains("CAST(\"Updated\" AS DATE)"), "{sql}");
    // Every field in the values, numbers without their decimals when whole.
    for name in ["'Kind'", "'Doc'", "'Income'", "'Updated'", "'Advisor'"] {
        assert!(sql.contains(name), "{name} in {sql}");
    }
    assert!(
        sql.contains("CAST(CAST(\"Income\" AS BIGINT) AS VARCHAR)"),
        "{sql}"
    );
}

#[test]
fn without_identity_roles_its_columns_are_null() {
    let cut = Cut::parse("2026-10-31").unwrap();
    let r = run(&cut);
    let yaml = CLIENTS
        .replace(", roles: [document_type]", "")
        .replace(", roles: [document_number]", "")
        .replace(", roles: [display_name]", "")
        .replace(", roles: [updated]", "");
    let m = Mapping::parse(&yaml).unwrap();
    let now = run_findings(&r).unwrap();
    let sql = advisor_records(&r, "s", &m, now.relations())
        .unwrap()
        .unwrap()
        .sql;
    assert!(
        sql.contains("CAST(NULL AS VARCHAR) AS document_type"),
        "{sql}"
    );
    assert!(
        sql.contains("CAST(NULL AS VARCHAR) AS display_name"),
        "{sql}"
    );
    assert!(sql.contains("CAST(NULL AS DATE) AS last_update"), "{sql}");
}

#[test]
fn the_newest_cut_replaces_the_earlier_ones() {
    let cut = Cut::parse("2026-10-31").unwrap();
    let (count, delete) = earlier_records(&run(&cut)).unwrap();
    assert!(
        count.sql.starts_with("SELECT count(*) FROM"),
        "{}",
        count.sql
    );
    assert!(delete.sql.contains("\"chart_advisor_records\""));
    assert!(delete
        .sql
        .ends_with("WHERE dataset = 'clients' AND cut < DATE '2026-10-31'"));
}

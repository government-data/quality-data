use super::*;
use quality::bundle::RunAs;

fn path(ns: &str) -> TablePath {
    TablePath {
        catalog: "lake".into(),
        namespace: ns.into(),
        table: "advisors".into(),
    }
}

fn job() -> Job<'static> {
    Job {
        run: "0b9c6a1e-0000-4000-8000-0000000000e8",
        kind: "directory",
        dataset: Some("advisors"),
        cut: Some("2026-10-31"),
        attempt: 1,
        run_seq: None,
        catalog_commit: Some("c0ffee"),
    }
}

const ADVISORS: &str = "dataset: advisors
source: advisors
key: [Code]
fields:
  Code: { column: code, type: text }
  State: { column: state, type: text, roles: [active], active_values: [ACTIVE] }
  Office: { column: office, type: text, roles: [advisor_office] }
  Mail: { column: mail, type: text, roles: [advisor_email] }
";

#[test]
fn the_directory_step_pins_the_cut_then_reads_its_pages_as_its_own_user() {
    let mapping = Mapping::parse(ADVISORS).unwrap();
    let types = BTreeMap::new();
    let input = DirectoryInput {
        mapping: &mapping,
        silver: Some(path("advisors_silver")),
        bronze: path("advisors_bronze"),
        load: Some("load-3"),
        across: None,
        bronze_types: &types,
    };
    let b = directory(&job(), &input).unwrap();
    assert!(b.well_formed());
    assert_eq!(b.kind, "directory");
    let pin = &b.statements[0];
    assert_eq!(
        (pin.id.as_str(), pin.run_as),
        ("silver_snapshot", RunAs::Report)
    );
    let pages: Vec<_> = b.statements[1..].iter().collect();
    assert_eq!(pages.len(), 10);
    assert_eq!(pages[0].id, "advisor_directory_0");
    for p in &pages {
        // Its own user, `job_directory_advisors`: never the rules user,
        // whose bare SELECT the engine refuses.
        assert_eq!(p.run_as, RunAs::Job);
        assert!(matches!(
            &p.expects,
            Expect::Values { columns, max_rows: 1000 } if columns.len() == 4
        ));
        assert!(
            p.sql.contains("FOR VERSION AS OF {{silver_snapshot}}"),
            "the cut's rows"
        );
    }
}

#[test]
fn a_mapping_that_is_not_the_directory_gets_the_pin_alone() {
    let mapping = Mapping::parse(
        "dataset: advisors\nsource: advisors\nfields:\n  Code: { column: code, type: text }\n",
    )
    .unwrap();
    let types = BTreeMap::new();
    let input = DirectoryInput {
        mapping: &mapping,
        silver: None,
        bronze: path("advisors_bronze"),
        load: None,
        across: None,
        bronze_types: &types,
    };
    let b = directory(&job(), &input).unwrap();
    let ids: Vec<&str> = b.statements.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, ["bronze_snapshot"]);
}

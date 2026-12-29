//! A staged release's items: what they are, what they need, and what
//! `config/upstream` holds after a stage (core decision 0114).

use std::collections::BTreeSet;

use super::*;
use crate::config_release::{DatasetIn, RulesIn, SourceIn, Submission};

const PEOPLE: &str = "dataset: people\nsource: people\nfrom: { source: crm, table: dbo.people }\n\
key: [Id]\nfields:\n  Id: { column: id, type: text }\n";
const PEOPLE2: &str =
    "dataset: people\nsource: people\nfrom: { source: crm, table: dbo.people2 }\n\
key: [Id]\nfields:\n  Id: { column: id, type: text }\n";

fn set(ids: &[&str]) -> BTreeSet<String> {
    ids.iter().map(|s| (*s).to_string()).collect()
}

fn release() -> Submission {
    Submission {
        version: "0.3.0".into(),
        source_tag: "v0.3.0".into(),
        source_commit: "ab".repeat(20),
        repository: "example-org/example-config".into(),
        sha256: "c".repeat(64),
        operator: "operator".into(),
        dry_run: false,
        datasets: vec![DatasetIn {
            dataset: "people".into(),
            mapping: PEOPLE.into(),
            rules: vec![
                RulesIn {
                    file: "reglas_globales.yaml".into(),
                    yaml: "dataset: people\n".into(),
                },
                RulesIn {
                    file: "Id.yaml".into(),
                    yaml: "dataset: people\nrules: []\n".into(),
                },
            ],
        }],
        sources: vec![SourceIn {
            name: "crm".into(),
            yaml: "driver: sqlserver\nserver: { host: db.example, port: 1433, database: CRM }\n"
                .into(),
        }],
        extras: Default::default(),
        documents: Vec::new(),
        layouts: Vec::new(),
        staged: true,
        seed: Vec::new(),
        dashboards: 2,
    }
}

#[test]
fn every_part_of_the_release_is_an_item_compared_with_main() {
    let s = release();
    let mut main = Snapshot::default();
    main.datasets.insert(
        "people".into(),
        Files {
            mapping: PEOPLE2.into(),
            rules: [(
                "Id.yaml".to_string(),
                "dataset: people\nrules: []\n".to_string(),
            )]
            .into_iter()
            .collect(),
        },
    );
    let mut upstream = Snapshot::default();
    upstream.datasets.insert(
        "people".into(),
        Files {
            mapping: PEOPLE.into(),
            rules: [("Old.yaml".to_string(), "x".to_string())]
                .into_iter()
                .collect(),
        },
    );
    let list = items(&s, &main, &upstream, &Existing::default());
    let got: Vec<(&str, &str)> = list.iter().map(|i| (i.id.as_str(), i.change)).collect();
    assert_eq!(
        got,
        [
            ("source:crm", "new"),
            ("dataset:people", "changed"),
            ("rules:people/reglas_globales.yaml", "new"),
            ("rules:people/Id.yaml", "same"),
            ("rules:people/Old.yaml", "removes"),
            ("dashboards", "new"),
        ]
    );
    assert_eq!(list[1].source.as_deref(), Some("crm"));
}

#[test]
fn a_dataset_needs_its_source_and_rules_their_dataset() {
    let s = release();
    let none = Snapshot::default();
    let ex = Existing::default();
    let alone = missing(&s, &set(&["rules:people/Id.yaml"]), &set(&[]), &none, &ex);
    assert_eq!(alone[0].needs, ["dataset:people"]);
    let dataset = missing(&s, &set(&["dataset:people"]), &set(&[]), &none, &ex);
    assert_eq!(dataset[0].needs, ["source:crm"]);
    // Chosen together, or the source loaded by an earlier stage: met.
    assert!(missing(
        &s,
        &set(&["dataset:people", "source:crm"]),
        &set(&[]),
        &none,
        &ex
    )
    .is_empty());
    assert!(missing(
        &s,
        &set(&["dataset:people"]),
        &set(&["source:crm"]),
        &none,
        &ex
    )
    .is_empty());
    // A source saved here meets it too.
    let saved = Existing {
        sources: set(&["crm"]),
        ..Existing::default()
    };
    assert!(missing(&s, &set(&["dataset:people"]), &set(&[]), &none, &saved).is_empty());
}

#[test]
fn upstream_takes_only_what_the_stage_loads() {
    let s = release();
    let mut upstream = Snapshot::default();
    upstream.datasets.insert(
        "people".into(),
        Files {
            mapping: PEOPLE2.into(),
            rules: [
                ("Old.yaml".to_string(), "x".to_string()),
                ("Id.yaml".to_string(), "before".to_string()),
            ]
            .into_iter()
            .collect(),
        },
    );
    // Only one rules file and the removal of another: the mapping stays.
    let after = upstream_after(
        &upstream,
        &s,
        &set(&["rules:people/reglas_globales.yaml", "rules:people/Old.yaml"]),
    );
    let people = &after.datasets["people"];
    assert_eq!(people.mapping, PEOPLE2);
    assert_eq!(
        people.rules.keys().collect::<Vec<_>>(),
        ["Id.yaml", "reglas_globales.yaml"]
    );
    assert_eq!(people.rules["Id.yaml"], "before");
    // Nothing chosen: nothing changes.
    assert_eq!(upstream_after(&upstream, &s, &set(&[])), upstream);
}

#[test]
fn main_after_a_stage_is_main_with_the_chosen_files_over_it() {
    let s = release();
    let mut main = Snapshot::default();
    main.datasets.insert(
        "people".into(),
        Files {
            mapping: PEOPLE2.into(),
            rules: [("Local.yaml".to_string(), "local".to_string())]
                .into_iter()
                .collect(),
        },
    );
    let touched = touched_after(&main, &s, &set(&["rules:people/Id.yaml"]));
    assert_eq!(touched.len(), 1);
    assert_eq!(touched[0].mapping, PEOPLE2);
    let files: Vec<&str> = touched[0].rules.iter().map(|r| r.file.as_str()).collect();
    assert_eq!(files, ["Id.yaml", "Local.yaml"]);
    assert!(touched_after(&main, &s, &set(&["dashboards"])).is_empty());
    assert!(touches_catalog(&set(&["source:crm"])));
    assert!(!touches_catalog(&set(&["dashboards", "campaign:x"])));
}

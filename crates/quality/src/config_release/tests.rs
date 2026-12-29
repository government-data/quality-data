//! A release checked whole: its shape, its mappings, its rules linted and
//! compiled with the release's and `main`'s mappings.

use super::*;

const PEOPLE: &str = "dataset: people\nsource: people\nfrom: { source: crm, table: dbo.people }\n\
key: [Id]\nfields:\n  Id: { column: id, type: text }\n  Kind: { column: kind, type: text }\n";
const OWNERS: &str = "dataset: owners\nsource: owners\nfrom: { source: hr, table: dbo.owners }\n\
key: [Code]\nfields:\n  Code: { column: code, type: text }\n";
const KIND: &str = r#"dataset: people
rules:
  - id: K-01
    field: Kind
    check: domain
    in: { list: kinds }
    severity: major
    cause: capture
    alert: Unknown kind
"#;
const GLOBALS: &str = "dataset: people\nlists:\n  kinds: [\"A\", \"B\"]\n";

fn submission(datasets: Vec<DatasetIn>) -> Submission {
    Submission {
        version: "0.3.0".into(),
        source_tag: "v0.3.0".into(),
        source_commit: "ab".repeat(20),
        repository: "example-org/example-config".into(),
        sha256: "c".repeat(64),
        operator: "operator".into(),
        dry_run: false,
        datasets,
        sources: Vec::new(),
        extras: Default::default(),
        documents: Vec::new(),
        layouts: Vec::new(),
        staged: false,
        seed: Vec::new(),
        dashboards: 0,
    }
}

fn dataset(name: &str, mapping: &str, rules: &[(&str, &str)]) -> DatasetIn {
    DatasetIn {
        dataset: name.into(),
        mapping: mapping.into(),
        rules: rules
            .iter()
            .map(|(f, y)| RulesIn {
                file: (*f).into(),
                yaml: (*y).into(),
            })
            .collect(),
    }
}

fn people() -> DatasetIn {
    dataset(
        "people",
        PEOPLE,
        &[("reglas_globales.yaml", GLOBALS), ("Kind.yaml", KIND)],
    )
}

#[test]
fn a_whole_release_compiles_with_its_global_rules() {
    let s = submission(vec![people(), dataset("owners", OWNERS, &[])]);
    check_shape(&s, "0.3.0").unwrap();
    check_compiles(&s, &[]).unwrap();
    assert_eq!(sources(&s), ["crm", "hr"]);
}

#[test]
fn a_rule_that_does_not_check_is_named_with_its_file_and_reason() {
    let s = submission(vec![dataset("people", PEOPLE, &[("Kind.yaml", KIND)])]);
    let r = check_compiles(&s, &[]).unwrap_err();
    // An unknown list: the lint names it first, as a save would.
    assert_eq!(r.reason, "people/Kind.yaml: lint");
}

#[test]
fn a_mapping_of_another_dataset_or_unreadable_is_refused() {
    let s = submission(vec![dataset("people", OWNERS, &[])]);
    assert_eq!(
        check_compiles(&s, &[]).unwrap_err().reason,
        "people/mapping: other_dataset"
    );
    let s = submission(vec![dataset("people", "dataset: [", &[])]);
    assert_eq!(
        check_compiles(&s, &[]).unwrap_err().reason,
        "people/mapping: unreadable"
    );
    let wrong = KIND.replace("dataset: people", "dataset: owners");
    let s = submission(vec![dataset("people", PEOPLE, &[("Kind.yaml", &wrong)])]);
    assert_eq!(
        check_compiles(&s, &[]).unwrap_err().reason,
        "people/Kind.yaml: other_dataset"
    );
}

#[test]
fn the_shape_is_checked_first() {
    let s = submission(vec![people()]);
    assert!(
        check_shape(&s, "0.3.1").is_err(),
        "the path's version is the body's"
    );
    let mut t = submission(vec![people()]);
    t.source_tag = "0.3.0".into();
    assert!(check_shape(&t, "0.3.0")
        .unwrap_err()
        .reason
        .contains("source_tag"));
    let twice = submission(vec![people(), people()]);
    assert!(check_shape(&twice, "0.3.0").is_err());
    let bad = submission(vec![dataset("people", PEOPLE, &[("../x.yaml", KIND)])]);
    assert!(check_shape(&bad, "0.3.0").is_err());
    assert!(check_shape(&submission(vec![]), "0.3.0").is_err());
}

#[test]
fn versions_are_semantic_names() {
    for ok in ["0.1.0", "1.2.3-rc.1", "10.0.0+b1"] {
        assert!(valid_version(ok), "{ok}");
    }
    for bad in ["", "v0.1.0", "0.1", "0.1.0;drop", "a.b.c", "0.1.0'"] {
        assert!(!valid_version(bad), "{bad}");
    }
}

fn source(name: &str, yaml: &str) -> SourceIn {
    SourceIn {
        name: name.into(),
        yaml: yaml.into(),
    }
}

#[test]
fn a_source_is_declared_without_its_secrets() {
    let d = declare(&source(
        "core_db",
        "driver: sqlserver\nfields:\n  database: core\n  port: 1433\n  trust_server_certificate: true\n",
    ))
    .unwrap();
    assert_eq!(d.driver, "sqlserver");
    assert_eq!(d.fields["port"], "1433");
    assert_eq!(d.fields["trust_server_certificate"], "true");
    assert!(!d.fields.contains_key("host"), "left for the administrator");
}

#[test]
fn a_declaration_with_a_secret_or_an_unknown_driver_is_refused() {
    let secret = declare(&source("crm", "driver: postgres\nfields:\n  password: x\n")).unwrap_err();
    assert!(secret.contains("password: a secret"), "{secret}");
    let driver = declare(&source("crm", "driver: db2\n")).unwrap_err();
    assert!(driver.contains("unknown"), "{driver}");
    let port = declare(&source("crm", "driver: mysql\nfields:\n  port: 0\n")).unwrap_err();
    assert!(port.contains("port: not a value"), "{port}");
    assert!(declare(&source("Bad-Name", "driver: mysql\n")).is_err());
    assert!(declare(&source("crm", "driver: mysql\nhost: x\n")).is_err());
}

#[test]
fn a_release_declaring_a_source_twice_or_badly_is_refused() {
    let mut s = submission(vec![dataset("people", PEOPLE, &[])]);
    s.sources = vec![source("crm", "driver: postgres\n")];
    assert!(check_shape(&s, "0.3.0").is_ok());
    s.sources.push(source("crm", "driver: postgres\n"));
    assert!(check_shape(&s, "0.3.0")
        .unwrap_err()
        .reason
        .contains("twice"));
    s.sources = vec![source("crm", "driver: postgres\nfields:\n  user: u\n")];
    assert!(check_shape(&s, "0.3.0").is_err());
}

#[test]
fn a_release_declaring_one_server_twice_is_refused() {
    let mut s = submission(vec![dataset("people", PEOPLE, &[])]);
    let at =
        |name: &str, fields: &str| source(name, &format!("driver: sqlserver\nfields:\n{fields}"));
    s.sources = vec![
        at("crm", "  host: 10.0.0.9\n  database: A\n"),
        at(
            "agencias",
            "  host: 10.0.0.9\n  port: 1434\n  database: B\n",
        ),
    ];
    assert!(
        check_shape(&s, "0.3.0").is_ok(),
        "another port, another server"
    );
    s.sources.push(at(
        "otra",
        "  host: 10.0.0.9.\n  port: 1433\n  database: C\n",
    ));
    let why = check_shape(&s, "0.3.0").unwrap_err().reason;
    assert!(
        why.contains("otra.yaml") && why.contains("10.0.0.9:1433") && why.contains("crm"),
        "{why}"
    );
}

const CAMPAIGN: &str = r#"name: Campaña inicial
name_en: Initial campaign
datasets: [people]
rules: { kind: marked, dimensions: [] }
owners: { kind: all }
starts_on: 2026-12-07
ends_on: 2027-06-06
goal: { kind: close_percent, target: 50 }
schedule:
  every: weekly
  weeks: 1
  weekday: 1
  time: "07:00"
  timezone: America/Bogota
  after_cut: false
  reminder_days: null
"#;
const WEEKLY: &str =
    "cron: \"0 5 * * 1\"\ntimezone: America/Bogota\nfires: cut\ndataset: people\nrerun: block\n";

fn extras_of(campaign: &str, schedule: &str) -> Extras {
    Extras {
        campaigns: vec![CampaignIn {
            name: "campana-inicial".into(),
            yaml: campaign.into(),
        }],
        schedules: vec![ScheduleIn {
            name: "people-weekly".into(),
            yaml: schedule.into(),
        }],
    }
}

#[test]
fn a_release_carries_a_campaign_and_a_schedule_of_its_datasets() {
    let now = chrono::Utc::now();
    let e = extras_of(CAMPAIGN, WEEKLY);
    assert_eq!(extras::check(&e, &["people"], now), Ok(()));
    let (spec, first) = extras::schedule(&e.schedules[0], &["people"], now).unwrap();
    assert_eq!(spec.dataset(), Some("people"));
    assert!(first > now);
    let c = extras::campaign(&e.campaigns[0], &["people"]).unwrap();
    assert_eq!(c.name_en.as_deref(), Some("Initial campaign"));
}

#[test]
fn a_campaign_or_schedule_of_another_dataset_or_broken_is_refused() {
    let now = chrono::Utc::now();
    let other = extras::check(&extras_of(CAMPAIGN, WEEKLY), &["owners"], now).unwrap_err();
    assert!(
        other.contains("dataset people: not in the catalog"),
        "{other}"
    );
    let broken = extras::check(&extras_of("name: [", WEEKLY), &["people"], now).unwrap_err();
    assert!(
        broken.starts_with("catalog/campaigns/campana-inicial.yaml"),
        "{broken}"
    );
    let never = WEEKLY.replace("0 5 * * 1", "not a cron");
    let never = extras::check(&extras_of(CAMPAIGN, &never), &["people"], now).unwrap_err();
    assert!(never.contains("when: it does not fire"), "{never}");
    let mut twice = extras_of(CAMPAIGN, WEEKLY);
    twice.schedules.push(twice.schedules[0].clone());
    assert!(extras::check(&twice, &["people"], now)
        .unwrap_err()
        .contains("twice"));
}

#[test]
fn a_submission_reads_its_campaigns_and_schedules_beside_its_datasets() {
    let body = serde_json::json!({
        "version": "0.3.0", "source_tag": "v0.3.0", "source_commit": "ab", "repository": "r",
        "sha256": "c", "operator": "o", "datasets": [],
        "campaigns": [{"name": "c1", "yaml": "name: x"}],
        "schedules": [{"name": "s1", "yaml": "cron: x"}],
    });
    let s: Submission = serde_json::from_value(body).unwrap();
    assert_eq!(s.extras.campaigns[0].name, "c1");
    assert_eq!(s.extras.schedules[0].name, "s1");
}

#[test]
fn a_campaign_saying_advisors_is_read_as_owners_for_one_version() {
    let old = CAMPAIGN.replace(
        "owners: { kind: all }",
        "advisors: { kind: office, office: \"12\" }",
    );
    let c = extras::campaign(&extras_of(&old, WEEKLY).campaigns[0], &["people"]).unwrap();
    assert_eq!(
        c.owners,
        crate::campaigns::OwnerScope::Group { group: "12".into() }
    );
    let list = CAMPAIGN.replace(
        "owners: { kind: all }",
        "advisors: { kind: list, advisors: [\"A1\", \"A2\"] }",
    );
    let c = extras::campaign(&extras_of(&list, WEEKLY).campaigns[0], &["people"]).unwrap();
    assert_eq!(
        c.owners,
        crate::campaigns::OwnerScope::List {
            codes: vec!["A1".into(), "A2".into()]
        }
    );
}

const DIRECTORY: &str = "dataset: owners\nsource: owners\nfrom: { source: hr, table: dbo.owners }\n\
key: [Code]\nowners:\n  labels:\n    es: { owner: asesor }\nfields:\n  Code: { column: code, type: text }\n  \
Mail: { column: mail, type: text, roles: [owner_email] }\n";
const OWNED: &str = "dataset: people\nsource: people\nfrom: { source: crm, table: dbo.people }\n\
key: [Id]\nfields:\n  Id: { column: id, type: text }\n  Kind: { column: kind, type: text }\n  \
Owner: { column: owner, type: text, roles: [dimension, owner] }\n";

#[test]
fn one_owners_directory_and_an_owner_only_beside_it() {
    let s = submission(vec![
        dataset("people", OWNED, &[]),
        dataset("owners", DIRECTORY, &[]),
    ]);
    check_compiles(&s, &[]).unwrap();
    let s = submission(vec![dataset("people", OWNED, &[])]);
    assert_eq!(
        check_compiles(&s, &[]).unwrap_err().reason,
        "people/mapping: owner_without_directory"
    );
    let second = DIRECTORY.replace("dataset: owners", "dataset: people");
    let s = submission(vec![
        dataset("owners", DIRECTORY, &[]),
        dataset("people", &second, &[]),
    ]);
    assert_eq!(
        check_compiles(&s, &[]).unwrap_err().reason,
        "people/mapping: owners_directory_twice"
    );
}

#[test]
fn a_table_links_the_owners_dashboard_in_its_global_rules() {
    let plain = OWNED.replace(", roles: [dimension, owner]", "");
    let globals = "dataset: people\n\nreferences:\n  owners: { dataset: owners, key: Code }\n\n\
        owners_dashboard:\n  reference: owners\n  field: Owner\n";
    let s = submission(vec![
        dataset("people", &plain, &[("reglas_globales.yaml", globals)]),
        dataset("owners", DIRECTORY, &[]),
    ]);
    check_compiles(&s, &[]).unwrap();
    let s = submission(vec![dataset(
        "people",
        &plain,
        &[("reglas_globales.yaml", globals)],
    )]);
    let reason = check_compiles(&s, &[]).unwrap_err().reason;
    // The reference reads no mapping, or the link has no directory.
    assert!(
        reason == "people/reglas_globales.yaml: owner_without_directory"
            || reason.starts_with("people: uncompiled"),
        "{reason}"
    );
    let other_key = globals.replace("key: Code", "key: Mail");
    let s = submission(vec![
        dataset("people", &plain, &[("reglas_globales.yaml", &other_key)]),
        dataset("owners", DIRECTORY, &[]),
    ]);
    assert_eq!(
        check_compiles(&s, &[]).unwrap_err().reason,
        "people/reglas_globales.yaml: owners_dashboard_key"
    );
    // The old role and the link at once.
    let s = submission(vec![
        dataset("people", OWNED, &[("reglas_globales.yaml", globals)]),
        dataset("owners", DIRECTORY, &[]),
    ]);
    assert_eq!(
        check_compiles(&s, &[]).unwrap_err().reason,
        "people/reglas_globales.yaml: owner_role_and_dashboard"
    );
}

//! What a map job's profile proposes once accepted whole (decisions 0038
//! and 0111): the engine (`quality-proposal`) over the profile's columns,
//! written by `quality-map-writer`. The mapping reads, its types follow the
//! aggregates, its rules lint against it with no error, each in its
//! field's file, ids `MAP-<Field>-<check>`, the installation's patterns in
//! its format rules.

use quality::mapping::{Kind, Mapping, Semantic};
use quality::proposal::{propose, ColumnProfile, Looks, Patterns, Proposal, TableProfile};
use quality_rules::lint::{lint, lint_globals, Severity};

fn column(name: &str, declared: &str, empty: u64, distinct: u64, looks: Looks) -> ColumnProfile {
    ColumnProfile {
        name: name.into(),
        declared_type: declared.into(),
        nullable: empty > 0,
        primary_key: false,
        empty,
        distinct,
        min_length: Some(1),
        max_length: Some(20),
        looks,
        owner_keys: None,
    }
}

fn profile() -> TableProfile {
    let sampled = 1000;
    let mut id = column("client_id", "INTEGER", 0, sampled, Looks::default());
    id.primary_key = true;
    TableProfile {
        source: "core".into(),
        table: "public.clients".into(),
        row_estimate: Some(25_000),
        sampled,
        columns: vec![
            id,
            column(
                "document",
                "VARCHAR",
                0,
                990,
                Looks {
                    document: 1000,
                    number: 1000,
                    ..Looks::default()
                },
            ),
            column(
                "email",
                "VARCHAR",
                100,
                880,
                Looks {
                    email: 890,
                    ..Looks::default()
                },
            ),
            column(
                "mobile",
                "VARCHAR",
                50,
                940,
                Looks {
                    mobile: 950,
                    number: 950,
                    ..Looks::default()
                },
            ),
            column("opened", "DATE", 0, 300, Looks::default()),
            column(
                "balance",
                "DECIMAL(14,2)",
                0,
                700,
                Looks {
                    number: 1000,
                    ..Looks::default()
                },
            ),
            column(
                "active",
                "VARCHAR",
                0,
                2,
                Looks {
                    flag: 1000,
                    ..Looks::default()
                },
            ),
            column("branch", "VARCHAR", 0, 12, Looks::default()),
        ],
    }
}

fn proposed(profile: &TableProfile, patterns: &Patterns) -> Proposal {
    propose(
        "clients",
        profile,
        patterns,
        &quality_dimensions::defaults(),
    )
    .unwrap()
}

#[test]
fn a_profile_proposes_a_mapping_of_its_table_with_types_from_its_aggregates() {
    let p = proposed(&profile(), &Patterns::default());
    let m = Mapping::parse(&p.mapping).unwrap();
    assert_eq!(m.source.value, "clients");
    let kind = |f: &str| {
        let f = &m.fields[f].value;
        (f.kind, f.semantic)
    };
    assert_eq!(kind("document"), (Kind::Text, Some(Semantic::Document)));
    assert_eq!(kind("email"), (Kind::Text, Some(Semantic::Email)));
    assert_eq!(kind("mobile"), (Kind::Text, Some(Semantic::Mobile)));
    assert_eq!(kind("opened").0, Kind::Date);
    assert_eq!(kind("balance"), (Kind::Number, Some(Semantic::Amount)));
    assert!(m.fields["email"].value.expires && m.fields["mobile"].value.expires);
    assert!(
        m.dashboard_shown(),
        "the dashboard is on unless switched off"
    );
}

#[test]
fn its_rules_lint_against_its_mapping_with_no_error_each_in_its_fields_file() {
    let p = proposed(&profile(), &Patterns::default());
    let schema = Mapping::parse(&p.mapping).unwrap().schema();
    assert_eq!(
        p.rules[0].0, "reglas_globales.yaml",
        "the global rules first"
    );
    for (file, yaml) in &p.rules {
        let report = if file == "reglas_globales.yaml" {
            lint_globals(yaml, &schema)
        } else {
            lint(yaml, &schema)
        };
        let errors: Vec<_> = report
            .findings
            .iter()
            .filter(|f| f.severity() == Severity::Error)
            .collect();
        assert!(errors.is_empty(), "{errors:?}\n{yaml}");
        let elsewhere = quality_rules::lint::placement(file, yaml, &report);
        assert!(elsewhere.is_empty(), "{file}: {elsewhere:?}");
    }
    let yaml = |file: &str| &p.rules.iter().find(|(f, _)| f == file).unwrap().1;
    assert!(yaml("email.yaml").contains("id: \"MAP-email-format\""));
    assert!(yaml("email.yaml").contains("named: email"));
    assert!(yaml("email.yaml").contains("origin: { process: map }"));
    assert!(yaml("balance.yaml").contains("id: \"MAP-balance-range\""));
    assert!(yaml("reglas_globales.yaml").contains("completeness:"));
}

#[test]
fn an_installations_patterns_are_the_ones_its_maps_profile_and_propose() {
    // Another country's document, and the rest as they are.
    let patterns: Patterns = serde_json::from_str(r#"{ "document": "9\\d{8}" }"#).unwrap();
    assert_eq!(patterns.document, r"9\d{8}");
    assert_eq!(patterns.email, Patterns::default().email);
    assert!(
        serde_json::from_str::<Patterns>(r#"{ "phone": "x" }"#).is_err(),
        "unknown kind"
    );
    let job = serde_json::json!({ "patterns": patterns });
    assert_eq!(Patterns::of_job(&job), patterns);
    assert_eq!(
        Patterns::of_job(&serde_json::json!({})),
        Patterns::default()
    );
    let p = proposed(&profile(), &patterns);
    let (_, yaml) = p.rules.iter().find(|(f, _)| f == "document.yaml").unwrap();
    assert!(yaml.contains(r#"pattern: "9\\d{8}""#), "{yaml}");
}

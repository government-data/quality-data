//! The engine's choices: the key's validations, negatives, a sampled key,
//! the owners' link, and an entity's catalog.

use quality_columns::{ColumnFacts, Looks, Role, Sample};
use quality_dimensions::{defaults, load, CheckSpec, MeasureSpec};
use quality_proposal::{propose, KeyMatch, Options, OwnersDirectory};
use quality_rules_model::{Dimension, Severity};

fn table() -> Vec<ColumnFacts> {
    vec![
        ColumnFacts::named("Nit", "VARCHAR"),
        ColumnFacts::named("Correo", "VARCHAR"),
        ColumnFacts::named("Saldo", "DECIMAL(14,2)"),
        ColumnFacts::named("CodAsesor", "VARCHAR"),
        ColumnFacts::named("Estado", "VARCHAR"),
    ]
}

#[test]
fn the_key_gets_its_validations_once_at_the_strongest_severity() {
    let options = Options {
        key: Some(vec!["Nit".into()]),
        ..Options::default()
    };
    let p = propose(&table(), &defaults(), &options);
    let nit = p.field("Nit").unwrap();
    let ids: Vec<&str> = nit.validations.iter().map(|v| v.id.as_str()).collect();
    assert_eq!(
        ids,
        ["MAP-Nit-required", "MAP-Nit-format", "MAP-Nit-unique"]
    );
    assert!(nit
        .validations
        .iter()
        .filter(|v| v.spec.check
            != CheckSpec::Format(quality_dimensions::FormatSpec::Pattern(
                quality_dimensions::PatternName::Document
            )))
        .all(|v| v.spec.severity == Severity::Blocking));
    let dims: Vec<Dimension> = nit.measures.iter().map(|m| m.dimension).collect();
    assert_eq!(
        dims,
        [
            Dimension::Completeness,
            Dimension::Validity,
            Dimension::Uniqueness
        ]
    );
    // Not in the key: no uniqueness.
    let p = propose(&table(), &defaults(), &Options::default());
    assert!(p
        .field("Nit")
        .unwrap()
        .validations
        .iter()
        .all(|v| v.id != "MAP-Nit-unique"));
    assert!(p.key.is_empty());
}

#[test]
fn an_amount_that_allows_negatives_loses_its_range_but_keeps_its_measure() {
    let p = propose(&table(), &defaults(), &Options::default());
    let saldo = p.field("Saldo").unwrap();
    assert!(saldo.validations.iter().any(|v| v.id == "MAP-Saldo-range"));
    let options = Options {
        negatives: ["Saldo".to_string()].into(),
        ..Options::default()
    };
    let p = propose(&table(), &defaults(), &options);
    let saldo = p.field("Saldo").unwrap();
    assert!(saldo.negatives && saldo.validations.is_empty());
    assert!(saldo
        .measures
        .iter()
        .any(|m| matches!(m.spec, MeasureSpec::Validity { .. })));
}

#[test]
fn a_sampled_unique_document_is_offered_as_the_key() {
    let mut columns = table();
    columns[0].sample = Some(Sample {
        rows: 1000,
        empty: 0,
        distinct: 1000,
        looks: Looks {
            document: 1000,
            ..Looks::default()
        },
        ..Sample::default()
    });
    let p = propose(&columns, &defaults(), &Options::default());
    assert_eq!(p.key, ["Nit"]);
    assert!(p.field("Nit").unwrap().key_candidate);
}

#[test]
fn owners_are_a_link_not_a_role_and_only_for_a_registered_name() {
    let p = propose(&table(), &defaults(), &Options::default());
    assert!(p.owners_dashboard.is_none());
    assert_eq!(p.with_role(Role::Dimension), ["CodAsesor"]);
    let dir = |names: &[&str], column: &str, share| OwnersDirectory {
        reference: "asesores".into(),
        names: names.iter().map(|n| (*n).to_string()).collect(),
        matches: vec![KeyMatch {
            column: column.into(),
            share,
        }],
    };
    let link_of = |d: OwnersDirectory| {
        let options = Options {
            owners: Some(d),
            ..Options::default()
        };
        propose(&table(), &defaults(), &options)
            .owners_dashboard
            .map(|l| (l.reference, l.field))
    };
    // Nothing registered: never, not even a column whose values all join.
    assert_eq!(link_of(dir(&[], "CodAsesor", 1.0)), None);
    // Values that join but a name not registered: never.
    assert_eq!(link_of(dir(&["CodResponsable"], "CodAsesor", 1.0)), None);
    // The registered name, compared without case nor separators, whatever
    // the sample counted.
    let want = Some(("asesores".to_string(), "CodAsesor".to_string()));
    assert_eq!(link_of(dir(&["cod_asesor"], "CodAsesor", 0.97)), want);
    assert_eq!(link_of(dir(&["CODASESOR"], "Otro", 0.0)), want);
    let estado = propose(&table(), &defaults(), &Options::default());
    let roles = &estado.field("Estado").unwrap().roles;
    assert_eq!(roles.len(), 1);
    assert!(roles[0].role == Role::Active && !roles[0].checked);
}

#[test]
fn an_entitys_catalog_changes_what_is_proposed() {
    let catalog = load(Some(concat!(
        "completitud:\n",
        "  owner_code: ~\n",
        "validez:\n",
        "  email: { kind: email, check: format, pattern: email, severity: bloqueante, alert: bad_format, label: format_email }\n",
    )))
    .unwrap();
    let p = propose(&table(), &catalog, &Options::default());
    assert!(p.field("CodAsesor").unwrap().validations.is_empty());
    let email = &p.field("Correo").unwrap().validations[0];
    assert_eq!(
        (email.id.as_str(), email.spec.severity),
        ("MAP-Correo-format", Severity::Blocking)
    );
}

/// Asientos (test.app, 2026-12-19) as the map profiled it: names
/// lowercased by Trino, no primary key reported, only the dates got a
/// proposal. Every column gets completeness at least; the debit and
/// credit are amounts; the unique identifier is offered as the key.
#[test]
fn a_ledger_table_gets_a_proposal_for_every_column() {
    let col = |name: &str, ty: &str, nullable: bool, empty: u64, distinct: u64, number: u64| {
        ColumnFacts {
            name: name.into(),
            declared_type: ty.into(),
            nullable,
            primary_key: false,
            sample: Some(Sample {
                rows: 300,
                empty,
                distinct,
                min_length: Some(1),
                max_length: Some(21),
                looks: Looks {
                    number,
                    ..Looks::default()
                },
            }),
        }
    };
    let columns = vec![
        col("asientoid", "integer", false, 0, 300, 300),
        col("fecha", "date", false, 0, 10, 0),
        col("cuentaid", "integer", false, 0, 80, 300),
        col("debito", "decimal(14,2)", false, 0, 151, 300),
        col("credito", "decimal(14,2)", false, 0, 151, 300),
        col("descripcion", "varchar(120)", true, 13, 287, 0),
        col("registrado", "timestamp(0)", false, 0, 10, 0),
    ];
    let p = propose(&columns, &defaults(), &Options::default());
    for c in &p.columns {
        assert!(
            c.measures
                .iter()
                .any(|m| m.dimension == Dimension::Completeness),
            "{}: {:?}",
            c.column,
            c.measures
        );
    }
    assert_eq!(p.key, ["asientoid"]);
    let id = p.field("asientoid").unwrap();
    assert!(id
        .measures
        .iter()
        .any(|m| m.dimension == Dimension::Uniqueness));
    assert!(!p.field("cuentaid").unwrap().key_candidate);
    for f in ["debito", "credito"] {
        let c = p.field(f).unwrap();
        assert!(
            c.measures
                .iter()
                .any(|m| m.dimension == Dimension::Validity),
            "{f}: {:?}",
            c.measures
        );
        assert_eq!(c.validations.len(), 1, "{f}: the non-negative range");
    }
}

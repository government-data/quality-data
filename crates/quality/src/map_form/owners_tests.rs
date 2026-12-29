//! The «Tablero de {{owners}}» control: offered only for a column named as
//! the directory registers an owner code's field.

use quality_columns::Looks;

use super::*;
use crate::map_form::choices::{options, Choices};
use crate::proposal::{proposed, ColumnProfile, TableProfile};

fn column(name: &str, empty: u64, owner_keys: Option<u64>) -> ColumnProfile {
    ColumnProfile {
        name: name.into(),
        declared_type: "VARCHAR".into(),
        nullable: empty > 0,
        primary_key: false,
        empty,
        distinct: 3,
        min_length: Some(6),
        max_length: Some(6),
        looks: Looks {
            document: 100 - empty,
            number: 100 - empty,
            ..Looks::default()
        },
        owner_keys,
    }
}

fn profile(owner_keys: [Option<u64>; 2]) -> TableProfile {
    TableProfile {
        source: "core".into(),
        table: "dbo.Cuentas".into(),
        row_estimate: None,
        sampled: 100,
        columns: vec![
            column("CodResponsable", 10, owner_keys[0]),
            column("Zona", 0, owner_keys[1]),
        ],
    }
}

fn dir(names: &[&str]) -> Directory {
    Directory {
        dataset: "asesores".into(),
        key: "CodigoEscalaAsesor".into(),
        code_fields: names.iter().map(|n| (*n).to_string()).collect(),
    }
}

fn control_with(p: &TableProfile, names: &[&str]) -> Option<ProposedOwnersOut> {
    let catalog = quality_dimensions::defaults();
    let mut opts = options(&Choices::default());
    opts.key = None;
    opts.owners = matches(p, &dir(names));
    control(&proposed(p, &catalog, &opts), Some("asesores"))
}

fn control_of(p: &TableProfile) -> Option<ProposedOwnersOut> {
    control_with(p, &["cod_responsable"])
}

#[test]
fn the_share_is_of_the_values_not_empty() {
    let found = matches(&profile([Some(81), Some(0)]), &dir(&["CodResponsable"])).unwrap();
    assert_eq!(found.reference, "asesores");
    assert_eq!(found.matches[0].column, "CodResponsable");
    assert!((found.matches[0].share - 0.9).abs() < 1e-9);
    assert!(found.matches[1].share.abs() < 1e-9);
    assert_eq!(found.names, ["CodResponsable"]);
    // Not counted (no directory when queued, or kept before): no share.
    let none = matches(&profile([None, None]), &dir(&["CodResponsable"])).unwrap();
    assert!(none.matches.is_empty());
    // No name registered: nothing, whatever the sample counted.
    assert!(matches(&profile([Some(100), Some(100)]), &dir(&[])).is_none());
}

#[test]
fn the_control_is_offered_only_for_a_registered_name() {
    let offered = control_of(&profile([Some(90), Some(0)])).expect("offered");
    assert_eq!(offered.directory, "asesores");
    assert_eq!(offered.proposed.as_deref(), Some("CodResponsable"));
    // Registered, whatever share the sample counted (or none counted).
    assert!(control_of(&profile([Some(40), Some(0)])).is_some());
    assert!(control_of(&profile([None, None])).is_some());
    // Nothing registered: never, even where every value joins (a Redeban
    // file's code meeting the advisors' keys by chance, 2026-12-28).
    assert!(control_with(&profile([Some(100), Some(100)]), &[]).is_none());
    // Registered, but the table has no column so named: never.
    assert!(control_with(&profile([Some(100), Some(100)]), &["CodAsesor"]).is_none());
    // Another registered name picks its column.
    let zona = control_with(&profile([Some(100), Some(100)]), &["ZONA"]).expect("offered");
    assert_eq!(zona.proposed.as_deref(), Some("Zona"));
    // No directory: never.
    let catalog = quality_dimensions::defaults();
    let p = profile([Some(90), Some(0)]);
    let mut opts = options(&Choices::default());
    opts.owners = matches(&p, &dir(&["CodResponsable"]));
    assert!(control(&proposed(&p, &catalog, &opts), None).is_none());
}

#[test]
fn the_proposed_field_is_always_in_the_list() {
    // A column whose values joined the directory but that reads as another
    // class than a code (a name, here): still proposed, so it must be one
    // of the choices, once.
    let p = profile([Some(95), None]);
    let catalog = quality_dimensions::defaults();
    let mut opts = options(&Choices::default());
    opts.key = None;
    opts.owners = matches(&p, &dir(&["CodResponsable"]));
    let mut tp = proposed(&p, &catalog, &opts);
    tp.columns[0].class = quality_columns::ColumnClass::Name;
    let offered = control(&tp, Some("asesores")).expect("offered");
    let chosen = offered.proposed.clone().unwrap();
    assert_eq!(chosen, "CodResponsable");
    assert_eq!(
        offered.candidates.iter().filter(|c| **c == chosen).count(),
        1,
        "{offered:?}"
    );
}

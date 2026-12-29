//! The «Tablero de {{owners}}» control: offered only for a column whose
//! sampled values are the directory's keys, as the map counted them.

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

fn control_of(p: &TableProfile) -> Option<ProposedOwnersOut> {
    let catalog = quality_dimensions::defaults();
    let mut opts = options(&Choices::default());
    opts.key = None;
    opts.owners = matches(p, "asesores");
    control(&proposed(p, &catalog, &opts), Some("asesores"))
}

#[test]
fn the_share_is_of_the_values_not_empty() {
    let found = matches(&profile([Some(81), Some(0)]), "asesores").unwrap();
    assert_eq!(found.reference, "asesores");
    assert_eq!(found.matches[0].column, "CodResponsable");
    assert!((found.matches[0].share - 0.9).abs() < 1e-9);
    assert!(found.matches[1].share.abs() < 1e-9);
    // Not counted (no directory when queued, or kept before): nothing.
    assert!(matches(&profile([None, None]), "asesores").is_none());
}

#[test]
fn the_control_is_offered_only_where_the_values_are_the_directorys() {
    let offered = control_of(&profile([Some(90), Some(0)])).expect("offered");
    assert_eq!(offered.directory, "asesores");
    assert_eq!(offered.proposed.as_deref(), Some("CodResponsable"));
    // Below the share asked: not offered.
    assert!(control_of(&profile([Some(40), Some(0)])).is_none());
    assert!(control_of(&profile([None, None])).is_none());
    // No directory: never.
    let catalog = quality_dimensions::defaults();
    let p = profile([Some(90), Some(0)]);
    let mut opts = options(&Choices::default());
    opts.owners = matches(&p, "asesores");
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
    opts.owners = matches(&p, "asesores");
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

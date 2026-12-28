//! What a person may add beyond the proposal: each dimension's cell and
//! validations from the catalog, or why it cannot be added to one field.

use quality_columns::ColumnFacts;
use quality_dimensions::{defaults, MeasureSpec};
use quality_proposal::{addable, find_addable, propose, Options, Unavailable};
use quality_rules_model::{Dimension, Pattern, ValidityKind};

fn column(name: &str, declared: &str) -> quality_proposal::ColumnProposal {
    let p = propose(
        &[ColumnFacts::named(name, declared)],
        &defaults(),
        &Options {
            key: Some(Vec::new()),
            ..Options::default()
        },
    );
    p.columns.into_iter().next().unwrap()
}

#[test]
fn uniqueness_off_the_key_brings_the_keys_validation() {
    let c = column("Correo", "VARCHAR");
    assert!(!c
        .measures
        .iter()
        .any(|m| m.dimension == Dimension::Uniqueness));
    let all = addable(&c, &defaults(), None);
    let u = find_addable(&all, Dimension::Uniqueness, None).unwrap();
    let ids: Vec<&str> = u.validations.iter().map(|v| v.id.as_str()).collect();
    assert_eq!(ids, ["MAP-Correo-unique"]);
    assert_eq!(u.validations[0].dimension, Dimension::Uniqueness);
    // Its own validity: e-mail only, no choice of kind.
    let kinds: Vec<_> = all
        .iter()
        .filter(|a| a.dimension == Dimension::Validity)
        .map(|a| a.kind())
        .collect();
    assert_eq!(kinds, [Some(ValidityKind::Email)]);
}

#[test]
fn validity_of_a_column_with_no_kind_offers_the_kinds_of_its_type() {
    let text = column("Observacion", "VARCHAR");
    let kinds: Vec<_> = addable(&text, &defaults(), None)
        .into_iter()
        .filter(|a| a.dimension == Dimension::Validity)
        .map(|a| a.kind().unwrap())
        .collect();
    assert_eq!(
        kinds,
        [
            ValidityKind::Document,
            ValidityKind::Name,
            ValidityKind::Email,
            ValidityKind::Phone
        ]
    );
    let all = addable(&text, &defaults(), None);
    let email = find_addable(&all, Dimension::Validity, Some(ValidityKind::Email)).unwrap();
    assert_eq!(email.validations[0].id, "MAP-Observacion-format");
    let flag = column("Activo", "BOOLEAN");
    let all = addable(&flag, &defaults(), None);
    assert!(all
        .iter()
        .any(|a| a.dimension == Dimension::Validity && a.unavailable == Some(Unavailable::NoKind)));
    assert!(find_addable(&all, Dimension::Validity, None).is_none());
}

#[test]
fn a_date_borrows_the_plain_dates_range() {
    let d = column("FechaCierre", "DATE");
    let all = addable(&d, &defaults(), None);
    let v = find_addable(&all, Dimension::Validity, None).unwrap();
    assert!(matches!(
        &v.cell.as_ref().unwrap().spec,
        MeasureSpec::Validity {
            kind: ValidityKind::Date,
            ..
        }
    ));
    assert_eq!(v.validations[0].spec.check.pattern(), Pattern::Range);
}

#[test]
fn pairs_sums_and_timeliness_without_a_date_are_not_one_fields() {
    let c = column("Saldo", "DECIMAL(14,2)");
    let why = |all: &[quality_proposal::Addable], d| {
        all.iter().find(|a| a.dimension == d).unwrap().unavailable
    };
    let all = addable(&c, &defaults(), None);
    assert_eq!(why(&all, Dimension::Accuracy), Some(Unavailable::Pair));
    assert_eq!(
        why(&all, Dimension::Consistency),
        Some(Unavailable::Expression)
    );
    assert_eq!(why(&all, Dimension::Timeliness), Some(Unavailable::NoDate));
    let all = addable(&c, &defaults(), Some("FecUltActualiza"));
    assert!(find_addable(&all, Dimension::Timeliness, None).is_some());
    // The update date itself is never listed under timeliness.
    let all = addable(&c, &defaults(), Some("Saldo"));
    assert!(!all.iter().any(|a| a.dimension == Dimension::Timeliness));
}

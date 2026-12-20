//! The shipped catalog, an entity's file over it, and what is refused.

use quality_columns::ColumnClass as C;
use quality_dimensions::{
    defaults, lint_entity, load, CheckSpec, FormatSpec, Language, LoadError, MeasureSpec,
    PatternName, Target,
};
use quality_rules_model::{Dimension as D, NamedFormat, Severity, ValidityKind};

#[test]
fn the_shipped_catalog_is_the_decisions_table() {
    let c = defaults();
    let check = |d, t| c.entry(d, t).and_then(|e| e.validation.clone());
    let doc = check(D::Validity, Target::Class(C::Document)).unwrap();
    assert_eq!(
        doc.check,
        CheckSpec::Format(FormatSpec::Pattern(PatternName::Document))
    );
    assert_eq!(doc.severity, Severity::Major);
    let req = check(D::Completeness, Target::Class(C::Document)).unwrap();
    assert_eq!(
        (req.check, req.severity),
        (CheckSpec::Required, Severity::Blocking)
    );
    let unique = check(D::Uniqueness, Target::Key).unwrap();
    assert_eq!(
        (unique.check, unique.severity),
        (CheckSpec::Unique, Severity::Blocking)
    );
    let mobile = check(D::Validity, Target::Class(C::Mobile)).unwrap();
    assert_eq!(
        mobile.check,
        CheckSpec::Format(FormatSpec::Named(NamedFormat::MobileCo))
    );
    let group = check(D::Completeness, Target::Class(C::GroupingCode)).unwrap();
    assert_eq!(group.severity, Severity::Minor);
    let amount = c.entry(D::Validity, Target::Class(C::Amount)).unwrap();
    assert_eq!(
        amount.measure,
        Some(MeasureSpec::Validity {
            kind: ValidityKind::Financial,
            min: None,
            max: None
        })
    );
    assert_eq!(
        amount.validation.as_ref().unwrap().check,
        CheckSpec::Range {
            min: Some("0".into()),
            max: None
        }
    );
    let birth = c.entry(D::Validity, Target::Class(C::BirthDate)).unwrap();
    assert_eq!(
        birth.measure,
        Some(MeasureSpec::Validity {
            kind: ValidityKind::Date,
            min: Some("1900-01-01".into()),
            max: Some(":cut".into())
        })
    );
    assert!(c
        .entry(D::Validity, Target::Class(C::Updated))
        .unwrap()
        .measure
        .is_none());
    assert_eq!(
        c.entry(D::Timeliness, Target::Class(C::Updated))
            .unwrap()
            .default_days,
        Some(0)
    );
    // Every class is measured for completeness (2026-12-19), with a
    // required check only where the table says so.
    for class in C::ALL {
        assert!(
            c.entry(D::Completeness, Target::Class(class)).is_some(),
            "{class:?}"
        );
    }
    assert!(c
        .entry(D::Completeness, Target::Class(C::Other))
        .unwrap()
        .validation
        .is_none());
    assert!(c.entries().iter().all(|e| e.dimension != D::Consistency));
    assert_eq!(c.text(&req.alert, Language::Es), Some("Campo vacío"));
    assert_eq!(c.text(&req.label, Language::En), Some("Not empty"));
}

#[test]
fn an_entity_replaces_removes_and_adds_entries_in_either_language() {
    let c = load(Some(
        "validez:\n  amount: ~\n  segment: { kind: document, check: format, pattern: number, severidad: x }\n",
    ));
    assert!(matches!(c, Err(LoadError::Parse { .. })), "{c:?}");
    let c = load(Some(concat!(
        "validez:\n",
        "  amount: ~\n",
        "  document: { kind: document, check: format, pattern: document, severity: bloqueante, alert: bad_format, label: format_document }\n",
        "completitud:\n",
        "  segment: { check: required, severity: menor, alert: empty, label: not_empty }\n",
        "texts:\n",
        "  empty: { es: \"Sin dato\", en: \"No value\" }\n",
    )))
    .unwrap();
    assert!(c.entry(D::Validity, Target::Class(C::Amount)).is_none());
    let doc = c.entry(D::Validity, Target::Class(C::Document)).unwrap();
    assert_eq!(
        doc.validation.as_ref().unwrap().severity,
        Severity::Blocking
    );
    let seg = c.entry(D::Completeness, Target::Class(C::Segment)).unwrap();
    assert_eq!(seg.validation.as_ref().unwrap().severity, Severity::Minor);
    assert_eq!(c.text("empty", Language::Es), Some("Sin dato"));
    // What the entity did not name stays quality's.
    assert!(c.entry(D::Uniqueness, Target::Key).is_some());
}

fn findings(yaml: &str) -> Vec<String> {
    match lint_entity(yaml) {
        Err(LoadError::Invalid(f)) => f.iter().map(ToString::to_string).collect(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn wrong_entries_are_refused_with_their_place() {
    let all = findings(concat!(
        "validity:\n",
        "  amount: { check: range, severity: major, alert: negative, label: range_non_negative }\n",
        "  email: { kind: email, check: fresh, severity: major, alert: empty, label: not_empty }\n",
        "  name: { kind: name, check: format, severity: major, alert: empty, label: not_empty }\n",
        "  date: { kind: date, check: required, alert: nope, label: not_empty, severity: major }\n",
        "  other: { kind: phone }\n",
        "completeness:\n",
        "  email: { check: required, alert: empty, label: not_empty }\n",
        "  date: { kind: date }\n",
        "  flag: { measure: false }\n",
        "  segment: { check: required, severity: minor, alert: empty, label: not_empty, unless: negatives }\n",
        "uniqueness:\n",
        "  key: { default_days: 3 }\n",
        "consistency:\n",
        "  amount: {}\n",
        "texts:\n",
        "  odd: { es: \"\", en: \"x\" }\n",
    ));
    for expected in [
        "validity.amount.kind: a validity measure needs its kind",
        "validity.amount.check: a range needs min, max or both",
        "validity.email.check: the form proposes required, format, range or unique",
        "validity.name.check: a format needs one of pattern or named",
        "validity.date.alert: no text `nope` under texts",
        "completeness.email.severity: a check needs its severity",
        "completeness.date.kind: only a validity entry has a kind",
        "completeness.flag: proposes nothing",
        "completeness.segment.unless: negatives is an amount's option",
        "uniqueness.key.default_days: only timeliness.updated takes default_days",
        "consistency.amount: consistency is never proposed",
        "texts.odd: needs both es and en",
    ] {
        assert!(
            all.iter().any(|f| f.starts_with(expected)),
            "{expected}\n{all:#?}"
        );
    }
}

#[test]
fn unknown_targets_and_keys_are_refused_where_they_are() {
    for yaml in [
        "validity:\n  telefono: {}\n",
        "validity:\n  email: { kind: email, colour: red }\n",
        "accuracy:\n  amount: { severity: grave }\n",
        "quality:\n  amount: {}\n",
    ] {
        let Err(LoadError::Parse { line, message, .. }) = lint_entity(yaml) else {
            panic!("{yaml}");
        };
        assert!(line.is_some(), "{yaml}: {message}");
    }
    assert_eq!(lint_entity(""), Ok(()));
}

#[test]
fn every_check_has_an_alert_in_both_languages() {
    use quality_rules_model::Pattern as P;
    let c = defaults();
    for p in [
        P::Required,
        P::Empty,
        P::Placeholder,
        P::Length,
        P::Format,
        P::Domain,
        P::Range,
        P::Fresh,
        P::Sum,
        P::Unique,
        P::Combination,
        P::Implies,
        P::Differs,
        P::Expression,
        P::DomainResolves,
    ] {
        for l in [Language::Es, Language::En] {
            let a = c.alert_for(p, l).unwrap_or_default();
            assert!(!a.trim().is_empty(), "{} {l:?}", p.name());
        }
    }
    // What Confiar's hand rules say for an empty field.
    assert_eq!(c.alert_for(P::Required, Language::Es), Some("Campo vacío"));
    assert_eq!(c.alerts(Language::En)["unique"], "Duplicate value");
}

#[test]
fn an_entity_overrides_or_removes_an_alert_and_a_wrong_one_is_refused() {
    use quality_rules_model::Pattern as P;
    let c = load(Some(concat!(
        "alerts:\n",
        "  required: vacio\n",
        "  fresh: ~\n",
        "texts:\n",
        "  vacio: { es: \"Registre el dato\", en: \"Fill it in\" }\n",
    )))
    .unwrap();
    assert_eq!(
        c.alert_for(P::Required, Language::Es),
        Some("Registre el dato")
    );
    assert_eq!(c.alert_for(P::Fresh, Language::Es), None);
    let Err(LoadError::Invalid(all)) = load(Some("alerts:\n  nope: empty\n  format: missing\n"))
    else {
        panic!("refused")
    };
    let all: Vec<String> = all.iter().map(ToString::to_string).collect();
    assert!(
        all.contains(&"alerts.nope: not a check".to_string()),
        "{all:?}"
    );
    assert!(
        all.contains(&"alerts.format: no text `missing` under texts".to_string()),
        "{all:?}"
    );
}

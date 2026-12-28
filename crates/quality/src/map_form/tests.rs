//! The form's choices and change sets over a small table's proposal.

use std::collections::BTreeMap;

use quality_columns::{ColumnFacts, Looks};
use quality_map_writer::Change;

use super::choices::{accepted, options, ChoiceError, Choices, ColumnChoice};
use super::editor::changes::{translate, ChangeIn, Known, Touches, Unknown};
use crate::proposal::{facts, proposed, ColumnProfile, TableProfile};

fn column(name: &str, declared: &str, looks: Looks) -> ColumnProfile {
    ColumnProfile {
        name: name.into(),
        declared_type: declared.into(),
        nullable: false,
        primary_key: name == "client_id",
        empty: 0,
        distinct: 1000,
        min_length: Some(1),
        max_length: Some(20),
        looks,
        owner_keys: None,
    }
}

fn profile() -> TableProfile {
    TableProfile {
        source: "core".into(),
        table: "public.clients".into(),
        row_estimate: Some(1000),
        sampled: 1000,
        columns: vec![
            column("client_id", "INTEGER", Looks::default()),
            column(
                "email",
                "VARCHAR",
                Looks {
                    email: 990,
                    ..Looks::default()
                },
            ),
            column("balance", "DECIMAL(14,2)", Looks::default()),
        ],
    }
}

fn choice(column: &str) -> ColumnChoice {
    ColumnChoice {
        column: column.into(),
        ..ColumnChoice::default()
    }
}

fn choices(columns: Vec<ColumnChoice>) -> Choices {
    Choices {
        dashboard: true,
        key: vec!["client_id".into()],
        columns,
        accuracy: true,
        timeliness: true,
        ..Choices::default()
    }
}

fn email_validation() -> String {
    let catalog = quality_dimensions::defaults();
    let c = choices(vec![]);
    let p = proposed(&profile(), &catalog, &options(&c));
    let email = p.columns.iter().find(|c| c.column == "email").unwrap();
    email
        .validations
        .first()
        .expect("email is validated")
        .id
        .clone()
}

#[test]
fn only_the_chosen_columns_and_validations_stay() {
    let catalog = quality_dimensions::defaults();
    let id = email_validation();
    let mut email = choice("email");
    email.validations = vec![id.clone()];
    email.severities.insert(id.clone(), "minor".into());
    let c = choices(vec![choice("client_id"), email]);
    let kept = accepted(proposed(&profile(), &catalog, &options(&c)), &c, &catalog).unwrap();
    let names: Vec<&str> = kept.columns.iter().map(|c| c.column.as_str()).collect();
    assert_eq!(names, ["client_id", "email"]);
    let email = &kept.columns[1];
    assert_eq!(email.validations.len(), 1);
    assert_eq!(email.validations[0].id, id);
    assert_eq!(
        email.validations[0].spec.severity,
        quality_rules::model::Severity::Minor
    );
    assert!(kept.columns[0].validations.is_empty());
    assert!(email.measures.is_empty(), "no dimension kept");
}

#[test]
fn a_choice_naming_what_is_not_there_is_refused() {
    let catalog = quality_dimensions::defaults();
    let p = || proposed(&profile(), &catalog, &options(&choices(vec![])));
    let c = choices(vec![choice("nope")]);
    assert_eq!(
        accepted(p(), &c, &catalog),
        Err(ChoiceError::NoColumn("nope".into()))
    );
    assert_eq!(
        accepted(p(), &choices(vec![]), &catalog),
        Err(ChoiceError::Empty)
    );
    let mut bad = choice("email");
    bad.roles = vec!["no_such_role".into()];
    let e = accepted(p(), &choices(vec![bad]), &catalog).unwrap_err();
    assert_eq!(
        (e.reason(), e.name()),
        ("unknown_name", Some("no_such_role"))
    );
    let mut bad = choice("email");
    bad.validations = vec!["MAP-email-invented".into()];
    let e = accepted(p(), &choices(vec![bad]), &catalog).unwrap_err();
    assert_eq!(e.reason(), "no_validation");
}

#[test]
fn changes_say_what_they_touch() {
    let f = || "email".to_string();
    assert_eq!(
        ChangeIn::Describe {
            field: f(),
            text: None
        }
        .touches(),
        Touches::Mapping
    );
    assert_eq!(
        ChangeIn::SetDashboard { shown: false }.touches(),
        Touches::Dashboard
    );
    assert_eq!(
        ChangeIn::RemoveCell {
            field: f(),
            dimension: "validity".into()
        }
        .touches(),
        Touches::Rules
    );
    assert_eq!(
        ChangeIn::RemoveField { field: f() }.touches(),
        Touches::Both
    );
}

#[test]
fn a_suggested_rule_is_the_servers_own_and_names_are_checked() {
    let catalog = quality_dimensions::defaults();
    let p = proposed(&profile(), &catalog, &options(&choices(vec![])));
    let fields: BTreeMap<String, _> = p
        .columns
        .iter()
        .map(|c| (c.field.clone(), c.clone()))
        .collect();
    let columns: BTreeMap<String, ColumnFacts> = facts(&profile())
        .into_iter()
        .map(|f| (f.name.clone(), f))
        .collect();
    let known = Known {
        catalog: &catalog,
        fields: &fields,
        columns: &columns,
        timeliness_date: None,
    };
    let email = &fields["email"];
    let id = email.validations[0].id.clone();
    let out = translate(
        &ChangeIn::AddRule {
            field: "email".into(),
            id: id.clone(),
        },
        &known,
    )
    .unwrap();
    assert!(
        matches!(&out[..], [Change::AddRule { validation, .. }] if validation == &email.validations[0])
    );
    let invented = ChangeIn::AddRule {
        field: "email".into(),
        id: "MAP-email-made-up".into(),
    };
    assert_eq!(
        translate(&invented, &known),
        Err(Unknown("MAP-email-made-up".into()))
    );
    let bad = ChangeIn::SetSeverity {
        file: "email.yaml".into(),
        id,
        severity: "fatal".into(),
    };
    assert_eq!(translate(&bad, &known), Err(Unknown("fatal".into())));
    let added = translate(
        &ChangeIn::AddField {
            column: "balance".into(),
            description: Some("  ".into()),
            roles: vec![],
            measures: vec![],
            validations: vec![],
            negatives: true,
            validity_kind: None,
        },
        &known,
    )
    .unwrap();
    match &added[..] {
        [Change::AddField(f)] => {
            assert_eq!(f.column, "balance");
            assert!(f.negatives);
            assert_eq!(f.description, None);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_dimension_not_proposed_is_added_with_its_validations() {
    use quality_rules::model::Dimension;
    let catalog = quality_dimensions::defaults();
    let mut email = choice("email");
    email.measures = vec!["uniqueness".into()];
    email.validations = vec!["MAP-email-unique".into()];
    let c = choices(vec![choice("client_id"), email]);
    let kept = accepted(proposed(&profile(), &catalog, &options(&c)), &c, &catalog).unwrap();
    let email = &kept.columns[1];
    let dims: Vec<Dimension> = email.measures.iter().map(|m| m.dimension).collect();
    assert_eq!(
        dims,
        [Dimension::Uniqueness],
        "validity and completeness removed"
    );
    let ids: Vec<&str> = email.validations.iter().map(|v| v.id.as_str()).collect();
    assert_eq!(ids, ["MAP-email-unique"]);
    // A pair is no cell of one field: refused.
    let mut bad = choice("email");
    bad.measures = vec!["consistency".into()];
    let c = choices(vec![bad]);
    let e = accepted(proposed(&profile(), &catalog, &options(&c)), &c, &catalog).unwrap_err();
    assert_eq!(
        (e.reason(), e.name()),
        ("unknown_name", Some("consistency"))
    );
}

#[test]
fn the_editor_adds_any_cell_the_catalog_offers() {
    let catalog = quality_dimensions::defaults();
    let p = proposed(&profile(), &catalog, &options(&choices(vec![])));
    let fields: BTreeMap<String, _> = p
        .columns
        .iter()
        .map(|c| (c.field.clone(), c.clone()))
        .collect();
    let columns = BTreeMap::new();
    let known = Known {
        catalog: &catalog,
        fields: &fields,
        columns: &columns,
        timeliness_date: Some("client_id"),
    };
    let add = |dimension: &str| {
        translate(
            &ChangeIn::AddCell {
                field: "email".into(),
                dimension: dimension.into(),
                kind: None,
            },
            &known,
        )
    };
    assert!(matches!(
        &add("uniqueness").unwrap()[..],
        [Change::AddCell { .. }]
    ));
    assert!(matches!(
        &add("timeliness").unwrap()[..],
        [Change::AddCell { .. }]
    ));
    assert_eq!(add("accuracy"), Err(Unknown("accuracy".into())));
    let rule = translate(
        &ChangeIn::AddRule {
            field: "email".into(),
            id: "MAP-email-unique".into(),
        },
        &known,
    )
    .unwrap();
    assert!(
        matches!(&rule[..], [Change::AddRule { validation, .. }] if validation.id == "MAP-email-unique")
    );
}

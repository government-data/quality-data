//! A new dataset written from the engine's proposal, then edited.

use quality_columns::ColumnFacts;
use quality_dimensions::{defaults, Language};
use quality_map_writer::{
    apply, field_file, new_dataset, Change, PatternTexts, RuleContext, Start,
};
use quality_proposal::{propose, Options};
use quality_rules_model::{parse, Severity, GLOBAL_FILE};

fn patterns() -> PatternTexts {
    PatternTexts {
        email: r"[^@\s]+@[^@\s]+\.[A-Za-z]{2,}".into(),
        mobile: r"3\d{9}".into(),
        document: r"\d{5,12}".into(),
        date: r"\d{4}-\d{2}-\d{2}.*".into(),
        number: r"-?\d+([.,]\d+)?".into(),
        flag: r"(?i)(s|n|si|no)".into(),
    }
}

fn columns() -> Vec<ColumnFacts> {
    [
        ("Nit", "VARCHAR"),
        ("TipIdnent", "VARCHAR"),
        ("Nombre", "VARCHAR"),
        ("Email", "VARCHAR"),
        ("FecNacimiento", "DATE"),
        ("FecUltActualiza", "DATE"),
        ("TotIngresos", "DECIMAL(18,2)"),
        ("TotEgresos", "DECIMAL(18,2)"),
        ("Oficina", "VARCHAR"),
    ]
    .into_iter()
    .map(|(n, t)| ColumnFacts::named(n, t))
    .collect()
}

/// The form's edits applied to the proposal's files.
fn edits() -> Vec<Change> {
    vec![
        Change::SetSeverity {
            file: field_file("Nit"),
            id: "MAP-Nit-format".into(),
            severity: Severity::Blocking,
        },
        Change::RemoveRule {
            file: field_file("Oficina"),
            id: "MAP-Oficina-required".into(),
        },
        Change::SetRoles {
            field: "Nit".into(),
            roles: vec![
                "document_number".into(),
                "entity".into(),
                "dimension".into(),
            ],
        },
        Change::SetNegatives {
            field: "TotEgresos".into(),
            on: true,
        },
        Change::RemoveField {
            field: "TotEgresos".into(),
        },
        Change::SetDashboard(false),
        Change::Describe {
            field: "Nombre".into(),
            text: Some("Nombre del cliente".into()),
        },
    ]
}

#[test]
fn a_proposal_becomes_files_that_read_and_edits_keep_them_reading() {
    let catalog = defaults();
    let pats = patterns();
    let ctx = RuleContext {
        catalog: &catalog,
        language: Language::Es,
        patterns: &pats,
    };
    let options = Options {
        key: Some(vec!["Nit".into()]),
        ..Options::default()
    };
    let proposal = propose(&columns(), &catalog, &options);
    let start = Start {
        dataset: "clientes",
        bronze: "clientes",
        source: "sqlserver",
        table: "DB.dbo.Clientes",
    };
    let files = new_dataset(start, &proposal, ctx).unwrap();
    assert!(files.mapping.contains("key: [Nit]\nfields:\n"));
    assert!(files.mapping.contains("  Nit: { column: \"Nit\", type: text, semantic: document, roles: [entity, document_number] }"));
    let nit = &files.rules[&field_file("Nit")];
    let file = parse(nit).unwrap();
    assert_eq!(file.rules.len(), 3);
    assert!(nit.contains("  - id: \"MAP-Nit-format\"\n    field: \"Nit\"\n    check: format\n    pattern: \"\\\\d{5,12}\"\n"));
    assert!(nit.contains("alert: \"Formato errado\""));
    let birth = &files.rules[&field_file("FecNacimiento")];
    // The catalog's dimension is written when it is not the pattern's.
    assert!(
        birth.contains(
            "check: range\n    min: \"1900-01-01\"\n    max: \":cut\"\n    dimension: validity\n"
        ),
        "{birth}"
    );
    let global = &files.rules[GLOBAL_FILE];
    let m = parse(global).unwrap().measures.unwrap().value;
    assert!(m.uniqueness.contains_key("Nit"));
    assert_eq!(m.accuracy.len(), 1);
    assert!(global.contains("    date: FecUltActualiza\n"));
    assert!(global.contains("FecNacimiento: { date: { min: \"1900-01-01\", max: \":cut\" } }"));

    let edits = edits();
    let after = apply("clientes", &files, &edits, ctx).unwrap();
    assert!(after.rules[&field_file("Nit")].contains(
        "severity: blocking\n    cause: capture\n    campaign: auto\n    alert: \"Formato errado\""
    ));
    assert!(after
        .mapping
        .contains("roles: [entity, document_number, dimension]"));
    assert!(!after.mapping.contains("TotEgresos"));
    assert!(after.mapping.contains("dashboard: false\n"));
    assert!(after
        .mapping
        .contains("description: \"Nombre del cliente\""));
    assert!(!after.rules.contains_key(&field_file("TotEgresos")));
    let g = parse(&after.rules[GLOBAL_FILE])
        .unwrap()
        .measures
        .unwrap()
        .value;
    assert!(g.accuracy.is_empty() && !g.validity.contains_key("TotEgresos"));
    // Its last rule removed, the field's file goes (no `rules: []` left).
    assert!(!after.rules.contains_key(&field_file("Oficina")));
    // One of several rules removed keeps the file with the others.
    let one = apply(
        "clientes",
        &files,
        &[Change::RemoveRule {
            file: field_file("Nit"),
            id: "MAP-Nit-format".into(),
        }],
        ctx,
    )
    .unwrap();
    assert_eq!(
        parse(&one.rules[&field_file("Nit")]).unwrap().rules.len(),
        2
    );
    assert!(one.rules.contains_key(GLOBAL_FILE));
    let missing = apply(
        "clientes",
        &files,
        &[Change::RemoveRule {
            file: field_file("Nit"),
            id: "nope".into(),
        }],
        ctx,
    );
    assert!(missing.is_err());
}

/// A change to the global rules' `measures:` leaves every other block
/// where the entity wrote it (`owners_dashboard` before `lists:` stays
/// there), so the file differs from the configuration's only by the edit.
#[test]
fn a_measure_edit_keeps_the_global_files_order() {
    let globals = "dataset: clientes\n\
        measures:\n  completeness: [Nit, Nombre]\n\
        references:\n  asesores: { dataset: asesores, key: Codigo }\n\n\
        # the owners' link\n\
        owners_dashboard:\n  reference: asesores\n  field: Nit\n\n\
        lists:\n  l: [a]\n";
    let before = quality_map_writer::DatasetFiles {
        mapping: "dataset: clientes\nsource: s\nfields:\n  Nit: { column: nit, type: text }\n  Nombre: { column: nombre, type: text }\n".into(),
        rules: [(GLOBAL_FILE.to_string(), globals.to_string())].into(),
    };
    let catalog = defaults();
    let pats = patterns();
    let ctx = RuleContext {
        catalog: &catalog,
        language: Language::Es,
        patterns: &pats,
    };
    let change = Change::RemoveCell {
        field: "Nombre".into(),
        dimension: quality_rules_model::Dimension::Completeness,
    };
    let after = apply("clientes", &before, &[change], ctx).unwrap();
    assert_eq!(
        after.rules[GLOBAL_FILE],
        globals.replace("completeness: [Nit, Nombre]", "completeness: [Nit]")
    );
}

/// The person removes accuracy from one field of a pair: the pair goes
/// whole (one field measures nothing alone); consistency's cell goes too.
#[test]
fn removing_accuracy_drops_the_pair_and_consistency_its_cell() {
    let globals = "dataset: clientes\n\
        measures:\n  completeness: [Ingresos, Egresos]\n\
        \x20 accuracy:\n    - { income: Ingresos, expenses: Egresos }\n\
        \x20 consistency:\n    Activo: { equals: [Pasivo, Patrimonio] }\n";
    let before = quality_map_writer::DatasetFiles {
        mapping: "dataset: clientes\nsource: s\nfields:\n  Ingresos: { column: i, type: number }\n  Egresos: { column: e, type: number }\n  Activo: { column: a, type: number }\n".into(),
        rules: [(GLOBAL_FILE.to_string(), globals.to_string())].into(),
    };
    let catalog = defaults();
    let pats = patterns();
    let ctx = RuleContext {
        catalog: &catalog,
        language: Language::Es,
        patterns: &pats,
    };
    use quality_rules_model::Dimension as D;
    let changes = [
        Change::RemoveCell {
            field: "Egresos".into(),
            dimension: D::Accuracy,
        },
        Change::RemoveCell {
            field: "Activo".into(),
            dimension: D::Consistency,
        },
    ];
    let after = apply("clientes", &before, &changes, ctx).unwrap();
    let text = &after.rules[GLOBAL_FILE];
    assert!(!text.contains("income"), "{text}");
    assert!(!text.contains("Activo"), "{text}");
    assert!(text.contains("completeness: [Ingresos, Egresos]"), "{text}");
}

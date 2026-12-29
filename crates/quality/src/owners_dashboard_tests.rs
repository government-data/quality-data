//! The owners' dashboard link's unit tests (decision 0112, ruling 10).

use super::*;

const CLIENTS: &str = "dataset: clientes\nsource: clientes\nkey: [Nit]\nfields:\n  \
    Nit: { column: nit, type: text }\n  CodAsesor: { column: cod, type: text }\n";
const OLD: &str = "dataset: clientes\nsource: clientes\nkey: [Nit]\nfields:\n  \
    Nit: { column: nit, type: text }\n  \
    CodAsesor: { column: cod, type: text, roles: [owner, dimension] }\n";
const DIRECTORY: &str = "dataset: asesores\nsource: asesores\nkey: [Codigo]\n\
    owners: {}\nfields:\n  Codigo: { column: cod, type: text }\n";
const GLOBALS: &str = "dataset: clientes\n\nreferences:\n  \
    asesores: { dataset: asesores, key: Codigo }\n\nowners_dashboard:\n  \
    reference: asesores\n  field: CodAsesor\n";

#[test]
fn the_global_rules_link_a_field_which_becomes_a_dimension() {
    let mut m = Mapping::parse(CLIENTS).unwrap();
    assert_eq!(m.owner_field(), None);
    apply(&mut m, Some(GLOBALS));
    assert_eq!(m.owner_field(), Some("CodAsesor"));
    assert!(m.fields["CodAsesor"]
        .value
        .roles
        .contains(&FieldRole::Dimension));
    let l = link(&m, Some(GLOBALS)).unwrap();
    assert_eq!(l.directory.as_deref(), Some("asesores"));
    assert_eq!(l.key.as_deref(), Some("Codigo"));
    assert!(!l.legacy);
    // The old role is the same link, said by the mapping.
    let old = Mapping::parse(OLD).unwrap();
    assert_eq!(old.owner_field(), Some("CodAsesor"));
    assert!(link(&old, None).unwrap().legacy);
}

#[test]
fn what_does_not_hold_against_the_directory_is_named() {
    let m = Mapping::parse(CLIENTS).unwrap();
    let dir = Some(("asesores", "Codigo"));
    assert!(problems("clientes", &m, Some(GLOBALS), dir).is_empty());
    assert_eq!(
        problems("clientes", &m, Some(GLOBALS), None),
        ["owner_without_directory"]
    );
    assert_eq!(
        problems("clientes", &m, Some(GLOBALS), Some(("otros", "Codigo"))),
        ["owners_dashboard_not_directory"]
    );
    assert_eq!(
        problems("clientes", &m, Some(GLOBALS), Some(("asesores", "Otro"))),
        ["owners_dashboard_key"]
    );
    assert_eq!(
        problems("asesores", &m, Some(GLOBALS), dir),
        ["owners_dashboard_self"]
    );
    let old = Mapping::parse(OLD).unwrap();
    assert_eq!(
        problems("clientes", &old, Some(GLOBALS), dir),
        ["owner_role_and_dashboard"]
    );
    assert!(problems("clientes", &old, None, dir).is_empty());
    assert!(problems("clientes", &m, None, None).is_empty());
    let d = Mapping::parse(DIRECTORY).unwrap();
    assert_eq!(
        directory([("asesores", &d), ("clientes", &m)]),
        Some(("asesores".into(), "Codigo".into()))
    );
}

#[test]
fn the_link_is_written_on_the_global_rules_and_taken_out() {
    let asked = Asked {
        directory: "asesores",
        key: "Codigo",
        field: "CodAsesor",
        reference: None,
    };
    // A reference already reading the directory whole is named.
    let had = "dataset: clientes\n# kept\nreferences:\n    \
        asesores: { dataset: asesores, key: Codigo }\n    \
        activos: { dataset: asesores, key: Codigo, where: \"Estado = 'A'\" }\n\n\
        lists:\n  l: [a]\n";
    let out = with_link("clientes", Some(had), Some(asked)).unwrap();
    assert!(
        out.starts_with("dataset: clientes\n# kept\nreferences:\n"),
        "{out}"
    );
    assert!(
        out.ends_with("owners_dashboard:\n  reference: asesores\n  field: CodAsesor\n"),
        "{out}"
    );
    assert_eq!(declared(&out).unwrap().field, "CodAsesor");
    // None: one is added, under the file's references.
    let only_where = had.replace("    asesores: { dataset: asesores, key: Codigo }\n", "");
    let out = with_link("clientes", Some(&only_where), Some(asked)).unwrap();
    assert!(
        out.contains("    asesores: { dataset: asesores, key: Codigo }\n"),
        "{out}"
    );
    let l = declared(&out).unwrap();
    assert_eq!(l.directory.as_deref(), Some("asesores"));
    // No global rules: a new file.
    let new = with_link("clientes", None, Some(asked)).unwrap();
    assert_eq!(
        new,
        "dataset: clientes\n\nreferences:\n  asesores: { dataset: asesores, key: Codigo }\n\n\
         owners_dashboard:\n  reference: asesores\n  field: CodAsesor\n"
    );
    // Set again: one link still; taken out: the references stay.
    let again = with_link("clientes", Some(&new), Some(asked)).unwrap();
    assert_eq!(again, new);
    let out = with_link("clientes", Some(&new), None).unwrap();
    assert_eq!(
        out,
        "dataset: clientes\n\nreferences:\n  asesores: { dataset: asesores, key: Codigo }\n"
    );
    // A name taken by another dataset's reference.
    let taken = "dataset: clientes\nreferences:\n  asesores: { dataset: otros, key: Id }\n";
    let out = with_link("clientes", Some(taken), Some(asked)).unwrap();
    assert_eq!(
        declared(&out).unwrap().reference.as_deref(),
        Some("asesores_owners")
    );
    // The map form's new file: `references: {}` opens a block for it.
    let skeleton = quality_map_writer::global_skeleton("redeban_ep");
    let out = with_link("redeban_ep", Some(&skeleton), Some(asked)).unwrap();
    assert!(out.contains("references:\n  asesores: { dataset: asesores, key: Codigo }\n"));
    assert!(!out.contains("references: {}"));
    assert_eq!(
        declared(&out).unwrap().reference.as_deref(),
        Some("asesores")
    );
    let commented = "dataset: x\nreferences: {} # none yet\nnamed: {}\n";
    let out = with_link("x", Some(commented), Some(asked)).unwrap();
    assert!(out.starts_with("dataset: x\nreferences: # none yet\n  asesores: "));
    assert!(out.contains("\nnamed: {}\n"));
    let flow = "dataset: clientes\nreferences: { x: { dataset: otros, key: Id } }\n";
    assert_eq!(
        with_link("clientes", Some(flow), Some(asked)),
        Err("references")
    );
    assert_eq!(
        with_link("clientes", Some("dataset: [\n"), None),
        Err("globals")
    );
}

/// A link the entity wrote before other blocks stays where it is: the
/// same link leaves the file as it is, another field is written in its
/// place (else the file differs from the configuration's on every save
/// and stays in «Cambios por exportar»).
#[test]
fn a_written_link_keeps_its_place_in_the_file() {
    let asked = Asked {
        directory: "asesores",
        key: "Codigo",
        field: "CodAsesor",
        reference: None,
    };
    let had = "dataset: clientes\nreferences:\n  asesores: { dataset: asesores, key: Codigo }\n\n\
        # the owners' link\nowners_dashboard:\n  reference: asesores\n  field: CodAsesor\n\n\
        lists:\n  l: [a]\n";
    assert_eq!(with_link("clientes", Some(had), Some(asked)).unwrap(), had);
    let other = Asked {
        field: "CodOficial",
        ..asked
    };
    let out = with_link("clientes", Some(had), Some(other)).unwrap();
    assert_eq!(out, had.replace("field: CodAsesor", "field: CodOficial"));
    let out = with_link("clientes", Some(had), None).unwrap();
    assert_eq!(
        out,
        "dataset: clientes\nreferences:\n  asesores: { dataset: asesores, key: Codigo }\n\n\
         # the owners' link\n\nlists:\n  l: [a]\n"
    );
}

/// The link is offered only where the global rules read the directory
/// whole by its key (decision 0112, as built): a `where` or another key
/// does not count.
#[test]
fn only_references_reading_the_directory_whole_may_be_linked() {
    let globals = "dataset: clientes\nreferences:\n  \
        asesores: { dataset: asesores, key: Codigo }\n  \
        activos: { dataset: asesores, key: Codigo, where: \"Estado = 'A'\" }\n  \
        por_cedula: { dataset: asesores, key: Cedula }\n  \
        otra: { dataset: oficinas, key: Codigo }\n";
    assert_eq!(
        references_to(Some(globals), ("asesores", "Codigo")),
        vec!["asesores"]
    );
    assert!(references_to(
        Some("dataset: detallado\nreferences: {}\n"),
        ("asesores", "Codigo")
    )
    .is_empty());
    assert!(references_to(None, ("asesores", "Codigo")).is_empty());
}

/// The join is the field a `domain` rule (or an `in_reference` expression)
/// checks against such a reference by its key; none when no rule says it or
/// two rules name different fields.
#[test]
fn the_join_comes_from_a_domain_rule_on_the_reference() {
    let refs = vec!["asesores".to_string()];
    let rule = "dataset: clientes\nrules:\n  - id: P-29\n    field: CodAsesor\n    \
        check: domain\n    in: { reference: asesores.Codigo }\n";
    assert_eq!(
        joined([rule], &refs, "Codigo"),
        Some(Joined {
            field: "CodAsesor".into(),
            reference: "asesores".into(),
            rule: "P-29".into(),
        })
    );
    assert_eq!(joined([rule], &refs, "Cedula"), None);
    let other = rule
        .replace("P-29", "P-31")
        .replace("CodAsesor", "CodOficial");
    assert_eq!(joined([rule, other.as_str()], &refs, "Codigo"), None);
    assert_eq!(joined(["dataset: clientes\n"], &refs, "Codigo"), None);
    // An expression says it too; a domain rule on the same field is named first.
    let expr = "dataset: clientes\nrules:\n  - id: P-30\n    field: CodAsesor\n    \
        check: expression\n    fails: \"NOT in_reference(CodAsesor, 'asesores.Codigo')\"\n";
    assert_eq!(
        joined([expr], &refs, "Codigo").map(|j| j.rule),
        Some("P-30".into())
    );
    assert_eq!(
        joined([expr, rule], &refs, "Codigo").map(|j| j.rule),
        Some("P-29".into())
    );
}

/// With several references to the directory, the link names the one asked.
#[test]
fn the_link_names_the_reference_asked() {
    let had = "dataset: clientes\nreferences:\n  a: { dataset: asesores, key: Codigo }\n  \
        b: { dataset: asesores, key: Codigo }\n";
    let asked = Asked {
        directory: "asesores",
        key: "Codigo",
        field: "CodAsesor",
        reference: Some("b"),
    };
    let out = with_link("clientes", Some(had), Some(asked)).unwrap();
    assert!(
        out.ends_with("owners_dashboard:\n  reference: b\n  field: CodAsesor\n"),
        "{out}"
    );
}

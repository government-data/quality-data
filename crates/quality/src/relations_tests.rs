use super::*;

const GLOBALS: &str = "dataset: clientes\n\nreferences:\n  \
    dueños: { dataset: duenos, key: Codigo }\n  \
    activos: { dataset: duenos, key: Codigo, where: \"Estado = 'A'\" }\n  \
    pagos: { dataset: pagos, key: Doc }\n  \
    otra: { dataset: otra, key: Id }\n";

const FIELD: &str = "dataset: clientes\nrules:\n  \
    - id: D-1\n    field: Dueno\n    check: domain\n    in: { reference: \"dueños.Codigo\" }\n  \
    - id: E-1\n    field: Dueno\n    check: expression\n    \
    fails: \"in_reference(Dueno, 'dueños.Codigo') AND NOT in_reference(Dueno, 'activos.Codigo')\"\n  \
    - id: E-2\n    field: Activo\n    check: expression\n    \
    fails: \"Activo = 'SI' AND NOT in_reference(Doc, 'pagos.Doc')\"\n  \
    - id: E-3\n    field: Activo\n    check: expression\n    \
    fails: \"in_reference(Doc, 'otra.Nombre')\"\n";

#[test]
fn every_reference_is_listed_with_its_where() {
    let found = declared(Some(GLOBALS));
    let names: Vec<_> = found.iter().map(|d| d.name.as_str()).collect();
    assert_eq!(names, ["activos", "dueños", "otra", "pagos"]);
    let activos = &found[0];
    assert_eq!(activos.dataset, "duenos");
    assert_eq!(activos.filter.as_deref(), Some("Estado = 'A'"));
    assert_eq!(found[1].filter, None);
    assert!(declared(Some("not: [yaml")).is_empty());
    assert!(declared(None).is_empty());
}

#[test]
fn the_fields_come_from_domain_rules_and_in_reference_by_the_key() {
    let all = relations(Some(GLOBALS), [GLOBALS, FIELD]);
    let by = |name: &str| all.iter().find(|r| r.reference.name == name).unwrap();
    assert_eq!(by("dueños").fields, ["Dueno"]);
    assert_eq!(by("dueños").rules, ["D-1", "E-1"]);
    assert_eq!(by("activos").fields, ["Dueno"]);
    assert_eq!(by("activos").rules, ["E-1"]);
    assert_eq!(by("pagos").fields, ["Doc"]);
    // Read by another column than its key: no join one can tell.
    assert!(by("otra").fields.is_empty());
    assert!(by("otra").rules.is_empty());
}

#[test]
fn a_domain_use_is_marked_as_such() {
    let refs = declared(Some(GLOBALS));
    let found = uses([FIELD], &refs);
    assert!(found
        .iter()
        .any(|u| u.rule == "D-1" && u.domain && u.field == "Dueno"));
    assert!(found.iter().any(|u| u.rule == "E-1" && !u.domain));
    // Rules that do not read leave nothing.
    assert!(uses(["rules: ["], &refs).is_empty());
}

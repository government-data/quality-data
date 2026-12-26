use quality_rules_model::{holds_nothing, GLOBAL_FILE};

#[test]
fn a_field_file_with_no_rules_holds_nothing() {
    assert!(holds_nothing("Nit.yaml", "dataset: d\nrules: []\n"));
    assert!(holds_nothing(
        "Nit.yaml",
        "dataset: d\n# a comment\nrules:\n"
    ));
    assert!(holds_nothing("Nit.yaml", "dataset: d\n"));
}

#[test]
fn the_global_rules_are_never_empty_to_remove() {
    assert!(!holds_nothing(GLOBAL_FILE, "dataset: d\nrules: []\n"));
}

#[test]
fn a_file_with_rules_or_declarations_is_kept() {
    let rule = "dataset: d\nrules:\n  - id: V-1\n    field: Nit\n    check: required\n";
    assert!(!holds_nothing("Nit.yaml", rule));
    let derived = "dataset: d\nderived:\n  edad: \"1\"\nrules: []\n";
    assert!(!holds_nothing("Nit.yaml", derived));
    let lists = "dataset: d\nlists:\n  tipos: [a, b]\nrules: []\n";
    assert!(!holds_nothing("Nit.yaml", lists));
}

#[test]
fn text_that_does_not_parse_is_kept() {
    assert!(!holds_nothing("Nit.yaml", "dataset: [\n"));
}

use super::*;

fn files(mapping: &str, rules: &[(&str, &str)]) -> Files {
    (
        mapping.into(),
        rules
            .iter()
            .map(|(f, y)| ((*f).into(), (*y).into()))
            .collect(),
    )
}

#[test]
fn only_files_changed_since_the_release_are_listed_with_their_repository_paths() {
    let base = files("m1\n", &[("a.yaml", "a\n"), ("b.yaml", "b\n")]);
    let main = files("m2\n", &[("a.yaml", "a\n"), ("c.yaml", "c\n")]);
    let got: Vec<(String, String, &str)> = changed("asesores", Some(&base), Some(&main))
        .into_iter()
        .map(|c| (c.file, c.path, c.change))
        .collect();
    assert_eq!(
        got,
        vec![
            (
                "mapping".into(),
                "catalog/datasets/asesores.yaml".into(),
                "changed"
            ),
            (
                "b.yaml".into(),
                "catalog/rules/asesores/b.yaml".into(),
                "removed"
            ),
            (
                "c.yaml".into(),
                "catalog/rules/asesores/c.yaml".into(),
                "added"
            ),
        ]
    );
}

#[test]
fn a_dataset_the_release_did_not_bring_has_nothing_to_export() {
    let main = files("m\n", &[]);
    assert!(changed("nuevo", None, Some(&main)).is_empty());
    let same = files("m\n", &[("a.yaml", "a\n")]);
    assert!(changed("igual", Some(&same), Some(&same)).is_empty());
}

#[test]
fn a_diff_has_git_headers_and_context_around_the_change() {
    let before = "1\n2\n3\n4\n5\n6\n7\n8\n";
    let after = "1\n2\n3\n4\nCINCO\n6\n7\n8\n";
    let d = unified_diff("catalog/datasets/x.yaml", Some(before), Some(after));
    assert_eq!(
        d,
        "diff --git a/catalog/datasets/x.yaml b/catalog/datasets/x.yaml\n\
         --- a/catalog/datasets/x.yaml\n+++ b/catalog/datasets/x.yaml\n\
         @@ -2,7 +2,7 @@\n 2\n 3\n 4\n-5\n+CINCO\n 6\n 7\n 8\n"
    );
}

#[test]
fn a_new_and_a_removed_file_diff_from_and_to_dev_null() {
    let added = unified_diff("p", None, Some("a\n"));
    assert!(added.contains("new file mode 100644\n--- /dev/null\n+++ b/p\n@@ -0,0 +1,1 @@\n+a\n"));
    let gone = unified_diff("p", Some("a\nb"), None);
    assert!(gone.contains("deleted file mode 100644\n--- a/p\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-a\n-b\n\\ No newline at end of file\n"));
}

#[test]
fn far_apart_changes_make_two_hunks() {
    let before: String = (1..=20).map(|n| format!("{n}\n")).collect();
    let after = before
        .replace("2\n", "dos\n")
        .replace("19\n", "diecinueve\n");
    let d = unified_diff("p", Some(&before), Some(&after));
    assert_eq!(d.matches("@@ -").count(), 2, "{d}");
}

#[test]
fn the_zip_carries_each_entry_stored_with_its_crc() {
    assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    let z = zip(&[("a/b.txt".into(), b"hola".to_vec())]);
    assert_eq!(&z[..4], &[0x50, 0x4b, 0x03, 0x04]);
    assert_eq!(&z[z.len() - 22..z.len() - 18], &[0x50, 0x4b, 0x05, 0x06]);
    assert!(z.windows(7).any(|w| w == b"a/b.txt"));
    assert_eq!(zip(&[("x".into(), vec![1])]), zip(&[("x".into(), vec![1])]));
}

#[test]
fn a_sources_monitoring_is_written_back_into_its_file_keeping_the_rest() {
    let release = "# Entregas\ndriver: files\nlocation: {bucket: files, prefix: ventas/}\nmonitoring:\n  sensitivity: 3\n\n# after\nfields: {}\n";
    let main = "monitoring:\n  enabled: true\n  sensitivity: 4\n";
    let got = with_monitoring(release, Some(main));
    assert_eq!(
        got,
        "# Entregas\ndriver: files\nlocation: {bucket: files, prefix: ventas/}\nmonitoring:\n  enabled: true\n  sensitivity: 4\n\n# after\nfields: {}\n"
    );
    // A file with none gets it at the end; none on main takes it out.
    assert_eq!(
        with_monitoring("driver: files", Some(main)),
        format!("driver: files\n{main}")
    );
    assert_eq!(
        with_monitoring(release, None),
        "# Entregas\ndriver: files\nlocation: {bucket: files, prefix: ventas/}\n\n# after\nfields: {}\n"
    );
    let c = source_change(
        "entregas",
        Some(release),
        Some("monitoring:\n  sensitivity: 3\n"),
        Some(main),
    )
    .unwrap();
    assert_eq!(c.path, "catalog/sources/entregas.yaml");
    assert!(c.after.as_deref().unwrap().contains("sensitivity: 4"));
    assert!(
        unified_diff(&c.path, c.before.as_deref(), c.after.as_deref())
            .contains("+  sensitivity: 4")
    );
    // Unchanged, or no release text kept: nothing to export.
    assert!(source_change("entregas", Some(release), Some(main), Some(main)).is_none());
    assert!(source_change("entregas", None, None, Some(main)).is_none());
    // The dashboard's check (decision 0116) alone: its line only, the
    // release's monitoring as it came.
    let on = format!(
        "{}dashboard: [\"ventas\"]\n",
        "monitoring:\n  sensitivity: 3\n"
    );
    let c = source_change(
        "entregas",
        Some(release),
        Some("monitoring:\n  sensitivity: 3\n"),
        Some(&on),
    )
    .unwrap();
    assert_eq!(
        c.after.as_deref().unwrap(),
        format!("{release}dashboard: [\"ventas\"]\n")
    );
    assert_eq!(
        monitoring_of(Some(&on)).as_deref(),
        Some("monitoring:\n  sensitivity: 3\n")
    );
}

#[test]
fn an_exported_rules_file_goes_formatted() {
    let release = "dataset: d\nrules:\n  - id: A\n    field: x\n    check: required\n";
    let edited = "dataset: d\nrules:\n  - field: \"x\"\n    id: A\n    check: required\n    severity: major\n";
    let base = files("m\n", &[("x.yaml", release)]);
    let main = files("m\n", &[("x.yaml", edited)]);
    let got = changed("d", Some(&base), Some(&main));
    assert_eq!(got.len(), 1);
    assert_eq!(
        got[0].after.as_deref(),
        Some("dataset: d\nrules:\n  - id: A\n    field: x\n    check: required\n    severity: major\n")
    );
}

//! The formatter (decision 0117): idempotent and meaning the same, on
//! generated files (proptest), on every rules file of `examples/rules`,
//! and on an entity's configuration when one is at hand
//! (`QUALITY_FORMAT_GOLDEN`, or Confiar's checkout beside this repository;
//! read only, never copied here), with no style warning the formatter
//! fixes left after it.

use std::path::{Path, PathBuf};

use proptest::prelude::*;
use quality_rules_compile::Schema;
use quality_rules_lint::{format, format_report, lint, meaning, rules_code, Code, Left};

/// The warnings the formatter must leave none of.
fn formatted_codes(yaml: &str) -> Vec<Code> {
    lint(yaml, &Schema::default())
        .findings
        .into_iter()
        .map(|f| f.code)
        .filter(|c| {
            matches!(
                c,
                Code::Tab
                    | Code::TrailingSpace
                    | Code::NeedlessQuotes
                    | Code::RuleSpacing
                    | Code::LostValue
                    | Code::Indentation
            )
        })
        .collect()
}

fn rules_files(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(dirs) = std::fs::read_dir(root) else {
        return out;
    };
    for dataset in dirs.flatten() {
        let dataset = dataset.path();
        if !dataset.is_dir() {
            continue;
        }
        for file in std::fs::read_dir(&dataset).unwrap().flatten() {
            let path = file.path();
            if path.extension().is_some_and(|e| e == "yaml") {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

/// Formats every file under `root`: same meaning, idempotent, no fixed
/// warning left. Returns (files, lines, lines changed).
fn golden(root: &Path) -> (usize, usize, usize) {
    let (mut files, mut lines, mut changed) = (0, 0, 0);
    for path in rules_files(root) {
        let yaml = std::fs::read_to_string(&path).unwrap();
        let out = format(&yaml);
        let name = path.display();
        assert!(meaning(&yaml).is_some(), "{name} reads");
        assert_eq!(meaning(&out), meaning(&yaml), "{name}: same meaning");
        assert_eq!(format(&out), out, "{name}: format twice is format once");
        assert_eq!(
            formatted_codes(&out),
            Vec::<Code>::new(),
            "{name}: warnings left\n{out}"
        );
        assert_eq!(
            comments(&out),
            comments(&yaml),
            "{name}: every comment kept"
        );
        files += 1;
        lines += yaml.lines().count();
        let before: Vec<&str> = yaml.lines().collect();
        let after: Vec<&str> = out.lines().collect();
        changed += diff_lines(&before, &after);
    }
    (files, lines, changed)
}

/// The comment lines of a file, trimmed and sorted.
fn comments(yaml: &str) -> Vec<&str> {
    let mut out: Vec<&str> = yaml
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with('#'))
        .collect();
    out.sort_unstable();
    out
}

/// Lines added or removed between two texts (a longest common
/// subsequence's complement).
fn diff_lines(a: &[&str], b: &[&str]) -> usize {
    let mut table = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            table[i][j] = if a[i] == b[j] {
                table[i + 1][j + 1] + 1
            } else {
                table[i + 1][j].max(table[i][j + 1])
            };
        }
    }
    a.len() + b.len() - 2 * table[0][0]
}

#[test]
fn every_example_formats_to_the_same_rules() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/rules");
    let (files, lines, changed) = golden(&root);
    assert!(files > 0);
    eprintln!("examples/rules: {files} files, {lines} lines, {changed} lines added or removed");
}

#[test]
fn an_entitys_configuration_formats_to_the_same_rules() {
    let root = std::env::var_os("QUALITY_FORMAT_GOLDEN").map_or_else(
        || {
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../../government-data-config-confiar/catalog/rules")
        },
        PathBuf::from,
    );
    if !root.is_dir() {
        eprintln!("no configuration at {}: skipped", root.display());
        return;
    }
    let (files, lines, changed) = golden(&root);
    eprintln!(
        "{}: {files} files, {lines} lines, {changed} lines added or removed",
        root.display()
    );
}

#[test]
fn a_flow_rule_on_one_line_is_written_as_a_block() {
    let yaml = "dataset: d\nrules:\n  - { id: A, field: \"x\", check: required, origin: { process: map } }\n";
    let f = format_report(yaml);
    assert_eq!(
        f.yaml,
        "dataset: d\nrules:\n  - id: A\n    field: x\n    check: required\n    origin: { process: map }\n"
    );
    assert!(f.left.is_empty());
}

#[test]
fn a_flow_rule_over_several_lines_is_left_and_said() {
    let yaml = "dataset: d\nrules:\n  - { id: A, field: x,\n      check: required }\n";
    let f = format_report(yaml);
    assert_eq!(f.yaml, yaml);
    assert_eq!(f.left, vec![Left::Rule { line: 3 }]);
    let codes: Vec<Code> = lint(yaml, &Schema::default())
        .findings
        .into_iter()
        .map(|f| f.code)
        .collect();
    assert!(codes.contains(&Code::NotFormatted), "{codes:?}");
}

#[test]
fn what_does_not_read_is_left_and_said() {
    let yaml = "rules:\n  - id: [A\n";
    assert_eq!(format(yaml), yaml);
    let codes: Vec<Code> = lint(yaml, &Schema::default())
        .findings
        .into_iter()
        .map(|f| f.code)
        .collect();
    assert!(codes.contains(&Code::NotFormatted), "{codes:?}");
}

#[test]
fn comments_stay_with_their_rule_and_key() {
    let yaml = "dataset: d
rules:
  # Above the first rule.
  - field: Nombre
    # Why it is blocking.
    severity: blocking
    id: R-1
    check: required # inline
  # Above the second.
  - id: R-2
    field: Nombre
    check: expression
    fails: \"length(Nombre) < 2   and  Nombre is not null\"
    dimension: validity
    # At the end of the rule.
";
    let out = format(yaml);
    assert_eq!(
        out,
        "dataset: d
rules:
  # Above the first rule.
  - id: R-1
    field: Nombre
    check: required # inline
    # Why it is blocking.
    severity: blocking

  # Above the second.
  - id: R-2
    field: Nombre
    check: expression
    fails: length(Nombre) < 2 AND Nombre IS NOT NULL
    dimension: validity
    # At the end of the rule.
"
    );
    let code = rules_code(&out);
    assert_eq!(code[1].id, "R-2");
    assert!(code[1].code.starts_with("# Above the second.\n- id: R-2"));
}

#[test]
fn a_long_condition_is_laid_out_in_lines() {
    let fails = "CASE WHEN Tipo = 'A' THEN Valor WHEN Tipo = 'B' THEN Otro ELSE 0 END > 100 \
                 and Estado = 'ACTIVO' and Fecha between '2020-01-01' and :cut";
    let yaml = format!(
        "dataset: d\nrules:\n  - id: R\n    field: Valor\n    check: expression\n    fails: \"{fails}\"\n    dimension: accuracy\n"
    );
    let out = format(&yaml);
    assert!(out.contains("    fails: >-\n      CASE\n"), "{out}");
    assert!(out.contains("      AND Estado = 'ACTIVO'\n"), "{out}");
    assert!(out.contains("BETWEEN '2020-01-01' AND :cut"), "{out}");
    assert_eq!(meaning(&out), meaning(&yaml));
    assert_eq!(format(&out), out);
}

// Generated files: rules with their keys in any order, values quoted or
// not, two or four spaces, expressions in any case and spacing, comments.

fn keyword_case(word: &'static str) -> impl Strategy<Value = String> {
    prop_oneof![
        Just(word.to_string()),
        Just(word.to_ascii_lowercase()),
        Just({
            let mut w = word.to_ascii_lowercase();
            w[..1].make_ascii_uppercase();
            w
        }),
    ]
}

fn spaces() -> impl Strategy<Value = String> {
    prop_oneof![
        Just(" ".to_string()),
        Just("  ".to_string()),
        Just("   ".to_string())
    ]
}

fn condition() -> impl Strategy<Value = String> {
    (
        keyword_case("AND"),
        keyword_case("OR"),
        keyword_case("IS"),
        keyword_case("NOT"),
        keyword_case("NULL"),
        spaces(),
        spaces(),
        prop::sample::select(vec!["'a  b'", "'x and y'", "'O''Brien'", "'#1'"]),
    )
        .prop_map(|(and, or, is, not, null, s1, s2, lit)| {
            format!("is_empty(Nombre){s1}{or} Nombre = {lit}{s2}{and} Edad {is} {not} {null}")
        })
}

fn quoted(value: String, style: u8) -> String {
    match style {
        0 => value,
        1 => format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\"")),
        _ => format!("'{}'", value.replace('\'', "''")),
    }
}

#[derive(Debug, Clone)]
struct GenRule {
    id: u32,
    keys: Vec<(String, String)>,
}

fn rule() -> impl Strategy<Value = GenRule> {
    (
        0u32..1000,
        condition(),
        0u8..3,
        0u8..2,
        prop::sample::select(vec!["blocking", "major", "minor"]),
        any::<bool>(),
        Just(()),
    )
        .prop_flat_map(|(id, fails, quote, alert_quote, severity, with_when, ())| {
            let mut keys: Vec<(String, String)> = vec![
                ("field".into(), quoted("Nombre".into(), alert_quote)),
                ("check".into(), "expression".into()),
                ("fails".into(), quoted(fails.clone(), quote)),
                ("dimension".into(), "validity".into()),
                ("severity".into(), severity.into()),
                ("alert".into(), quoted("Campo vacío".into(), alert_quote)),
                ("campaign".into(), "auto".into()),
                ("origin".into(), "{ process: map }".into()),
            ];
            if with_when {
                keys.push(("when".into(), quoted("Estado = 'ACTIVO'".into(), 1)));
            }
            Just(keys)
                .prop_shuffle()
                .prop_map(move |keys| GenRule { id, keys })
        })
}

fn file() -> impl Strategy<Value = String> {
    (
        prop::collection::vec(rule(), 1..4),
        prop::bool::ANY,
        prop::bool::ANY,
    )
        .prop_map(|(rules, four, comments)| {
            let pad = if four { "    " } else { "  " };
            let mut out = String::from("dataset: d\nrules:\n");
            for (n, r) in rules.iter().enumerate() {
                if comments {
                    out.push_str(&format!("{pad}# Rule {n}.\n"));
                }
                out.push_str(&format!("{pad}- id: R-{}-{n}\n", r.id));
                for (key, value) in &r.keys {
                    if comments && key == "severity" {
                        out.push_str(&format!("{pad}  # Why.\n"));
                    }
                    out.push_str(&format!("{pad}  {key}: {value}\n"));
                }
            }
            out
        })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn formatting_is_idempotent_and_keeps_the_meaning(yaml in file()) {
        let out = format(&yaml);
        prop_assert!(meaning(&yaml).is_some(), "{}", yaml);
        prop_assert_eq!(meaning(&out), meaning(&yaml), "{}\n---\n{}", yaml, out);
        prop_assert_eq!(format(&out), out.clone());
        prop_assert!(out.contains(" OR "), "{}", out);
        let first = out.lines().find(|l| l.trim_start().starts_with("- ")).unwrap_or_default();
        prop_assert!(first.starts_with("  - id: "), "{}", out);
        prop_assert_eq!(formatted_codes(&out), Vec::<Code>::new(), "{}", out);
    }
}

#[test]
fn a_comment_of_several_lines_above_a_rule_stays_whole() {
    let yaml = "dataset: d\nrules:\n  - id: A\n    field: x\n    check: required\n  # One line,\n  # and another.\n  - id: B\n    field: x\n    check: required\n";
    let out = format(yaml);
    assert_eq!(
        out,
        "dataset: d\nrules:\n  - id: A\n    field: x\n    check: required\n\n  # One line,\n  # and another.\n  - id: B\n    field: x\n    check: required\n"
    );
}

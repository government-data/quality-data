//! The entity's and the record's key (silver's `_entity_key`, the hashed
//! record keys of gold) on Trino 484: parts normalized and joined by `|`,
//! so two different tuples never give the same key, and a key of parts
//! without `|` is the plain join it always was (keys already in the lake
//! stay as they are). Runs when `QD_TRINO_URL` names a Trino.

mod trino;

use std::collections::BTreeMap;

use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::{Config, TestRng, TestRunner};
use quality::mapping::Mapping;
use quality_rules_trino::entity_key;
use serde_json::Value;
use trino::{rows, url};

const MAPPING: &str = "dataset: t
source: t
fields:
  A: { column: a, type: text, roles: [entity] }
  B: { column: b, type: text, roles: [entity] }
  C: { column: c, type: text, roles: [entity] }
";

/// A part as Trino normalizes it: trimmed of spaces, upper case, empty
/// is none.
fn normal(v: &str) -> Option<String> {
    let t = v.trim_matches(' ').to_uppercase();
    (!t.is_empty()).then_some(t)
}

fn tuples() -> Vec<[String; 3]> {
    let part = || {
        proptest::collection::vec(
            prop_oneof![
                Just("a"),
                Just("|"),
                Just("\\"),
                Just("p"),
                Just("s"),
                Just(" ")
            ],
            1..5,
        )
        .prop_map(|p| p.concat())
    };
    let strategy = (part(), part(), part()).prop_map(|(a, b, c)| [a, b, c]);
    let mut runner = TestRunner::new_with_rng(
        Config::default(),
        TestRng::deterministic_rng(proptest::test_runner::RngAlgorithm::ChaCha),
    );
    let mut out: Vec<[String; 3]> = [
        ["A|B", "C", "x"],
        ["A", "B|C", "x"],
        ["A\\", "B|C", "x"],
        ["A|B\\", "C", "x"],
        ["A\\|B", "C", "x"],
        ["A", "\\|B", "C"],
        ["a", "b", "c"],
    ]
    .iter()
    .map(|t| t.map(str::to_string))
    .collect();
    for _ in 0..400 {
        out.push(strategy.new_tree(&mut runner).unwrap().current());
    }
    out
}

#[tokio::test]
async fn different_tuples_give_different_keys_and_plain_ones_their_join() {
    let Some(base) = url() else { return };
    let mapping = Mapping::parse(MAPPING).unwrap();
    let names: Vec<String> = ["A", "B", "C"].map(str::to_string).to_vec();
    let all: Vec<&String> = names.iter().collect();
    let three = entity_key(&mapping, &all).unwrap();
    let one = entity_key(&mapping, &all[..1]).unwrap();
    let lit = |v: &str| format!("'{}'", v.replace('\'', "''"));
    let tuples = tuples();
    let values: Vec<String> = tuples
        .iter()
        .enumerate()
        .map(|(i, [a, b, c])| format!("({i}, {}, {}, {})", lit(a), lit(b), lit(c)))
        .collect();
    let sql = format!(
        "SELECT i, {three}, {one} FROM (VALUES {}) t(i, \"A\", \"B\", \"C\") ORDER BY i",
        values.join(", ")
    );
    let got = rows(&base, &sql).await;
    assert_eq!(got.len(), tuples.len());
    let mut seen: BTreeMap<String, Vec<Option<String>>> = BTreeMap::new();
    for (row, t) in got.iter().zip(&tuples) {
        let parts: Vec<Option<String>> = t.iter().map(|v| normal(v)).collect();
        let key = row[1].as_str().map(str::to_string);
        let single = row[2].as_str().map(str::to_string);
        assert_eq!(single, parts[0], "one part is the part itself: {t:?}");
        if parts.iter().any(Option::is_none) {
            assert_eq!(row[1], Value::Null, "a missing part: no key: {t:?}");
            continue;
        }
        let parts_set: Vec<String> = parts.iter().flatten().cloned().collect();
        let key = key.expect("a key");
        if parts_set.iter().all(|p| !p.contains('|')) {
            assert_eq!(key, parts_set.join("|"), "a plain key is unchanged: {t:?}");
        }
        if let Some(other) = seen.get(&key) {
            assert_eq!(other, &parts, "{key:?} given to two tuples");
        }
        seen.insert(key, parts);
    }
}

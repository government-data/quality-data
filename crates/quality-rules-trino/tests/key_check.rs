//! The map form's key check (decision 0111): how unique a chosen key is,
//! counted with the very normalization silver's `_entity_key` and gold's
//! record key use. The SQL is checked for every generated mapping; the
//! counts against Trino 484 when `QD_TRINO_URL` names one.

mod trino;

use std::collections::BTreeMap;

use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::{Config, TestRng, TestRunner};
use quality::mapping::Mapping;
use quality_rules_trino::{
    derive_silver_from, entity_key, key_duplicates, Cut, TablePath, KEY_CHECK_COLUMNS,
};
use serde_json::Value;
use trino::{rows, url};

/// A mapping of `fields` (name, document?, number?), those in `entity`
/// with the `entity` role, so its silver derive writes their `_entity_key`.
fn mapping(fields: &[(String, bool, bool)], entity: &[usize]) -> Mapping {
    let mut yaml = String::from("dataset: t\nsource: t\nfields:\n");
    for (i, (name, document, number)) in fields.iter().enumerate() {
        let kind = if *number { "number" } else { "text" };
        let semantic = if *document {
            ", semantic: document"
        } else {
            ""
        };
        let roles = if entity.contains(&i) {
            ", roles: [entity]"
        } else {
            ""
        };
        yaml.push_str(&format!(
            "  {name}: {{ column: c{i}, type: {kind}{semantic}{roles} }}\n"
        ));
    }
    Mapping::parse(&yaml).expect("a generated mapping parses")
}

fn fields() -> impl Strategy<Value = (Vec<(String, bool, bool)>, Vec<usize>)> {
    proptest::collection::vec((any::<bool>(), any::<bool>()), 1..6).prop_flat_map(|flags| {
        let n = flags.len();
        let fields: Vec<(String, bool, bool)> = flags
            .into_iter()
            .enumerate()
            .map(|(i, (d, num))| (format!("F{i}"), d, num))
            .collect();
        (
            Just(fields),
            proptest::sample::subsequence((0..n).collect::<Vec<_>>(), 1..=n),
        )
    })
}

proptest! {
    /// The check's key is, character for character, the `_entity_key` a
    /// silver derive writes for the same fields in the same order.
    #[test]
    fn the_checks_key_is_silvers_entity_key((fields, chosen) in fields()) {
        let m = mapping(&fields, &chosen);
        let names: Vec<&String> = chosen.iter().map(|i| &fields[*i].0).collect();
        let expected = entity_key(&m, &names).unwrap();
        let check = key_duplicates("\"x\"", &m, &names).unwrap();
        let read = format!("SELECT {expected} AS k FROM \"x\" s");
        prop_assert!(check.contains(&read));
        let silver = TablePath {
            catalog: "lake".into(),
            namespace: "t_silver".into(),
            table: "t".into(),
        };
        let cut = Cut::parse("2026-12-20").unwrap();
        let derive = derive_silver_from(&silver, &m, ("\"b\"", &cut), "l", "d", |_| {
            quality::layers::SourceClass::Other
        })
        .unwrap();
        prop_assert!(derive.sql.contains(&expected), "silver writes the same key");
        // Nothing but counts leaves the check.
        for c in KEY_CHECK_COLUMNS {
            let column = format!("AS \"{c}\"");
            prop_assert!(check.contains(&column));
        }
    }
}

#[test]
fn an_unknown_field_is_refused_not_a_panic() {
    let m = mapping(&[("A".into(), false, false)], &[]);
    let b = "B".to_string();
    assert!(key_duplicates("\"x\"", &m, &[&b]).is_err());
}

fn tuples() -> Vec<[String; 2]> {
    let part = || {
        proptest::collection::vec(
            prop_oneof![
                Just("a"),
                Just("A"),
                Just(" "),
                Just("|"),
                Just("0"),
                Just("7"),
                Just("-")
            ],
            0..4,
        )
        .prop_map(|p| p.concat())
    };
    let strategy = (part(), part()).prop_map(|(a, b)| [a, b]);
    let mut runner = TestRunner::new_with_rng(
        Config::default(),
        TestRng::deterministic_rng(proptest::test_runner::RngAlgorithm::ChaCha),
    );
    (0..300)
        .map(|_| strategy.new_tree(&mut runner).unwrap().current())
        .collect()
}

/// On Trino: the check's counts are those of grouping the very keys
/// `_entity_key`'s expression gives the same rows.
#[tokio::test]
async fn the_counts_are_those_of_silvers_keys() {
    let Some(base) = url() else { return };
    let fields = [
        ("Doc".to_string(), true, false),
        ("Code".to_string(), false, false),
    ];
    let m = mapping(&fields, &[0, 1]);
    let names: Vec<&String> = fields.iter().map(|f| &f.0).collect();
    let lit = |v: &str| format!("'{}'", v.replace('\'', "''"));
    let tuples = tuples();
    let values: Vec<String> = tuples
        .iter()
        .map(|[a, b]| format!("({}, {})", lit(a), lit(b)))
        .collect();
    let from = format!(
        "(SELECT * FROM (VALUES {}) v(\"Doc\", \"Code\"))",
        values.join(", ")
    );
    let keys = rows(
        &base,
        &format!("SELECT {} FROM {from} s", entity_key(&m, &names).unwrap()),
    )
    .await;
    let mut by_key: BTreeMap<Option<String>, u64> = BTreeMap::new();
    for row in &keys {
        *by_key
            .entry(row[0].as_str().map(str::to_string))
            .or_default() += 1;
    }
    let keyless = by_key.get(&None).copied().unwrap_or(0);
    let repeated: Vec<u64> = by_key
        .iter()
        .filter(|(k, n)| k.is_some() && **n > 1)
        .map(|(_, n)| *n)
        .collect();
    let got = rows(&base, &key_duplicates(&from, &m, &names).unwrap()).await;
    let n = |v: &Value| v.as_u64().expect("a count");
    assert_eq!(got.len(), 1);
    assert_eq!(n(&got[0][0]), tuples.len() as u64);
    assert_eq!(n(&got[0][1]), keyless);
    assert_eq!(n(&got[0][2]), repeated.len() as u64);
    assert_eq!(n(&got[0][3]), repeated.iter().sum::<u64>());
}

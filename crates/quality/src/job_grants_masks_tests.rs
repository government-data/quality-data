//! The console's column masks (the user's ruling of 2026-12-20): a run
//! whose asker may not see a dataset's personal data reads every source
//! column of its bronze and silver masked by Trino.

use std::collections::BTreeMap;

use super::*;
use crate::mapping::Mapping;

const TARGET: &str = "r0b9c6a1e000040008000000000000091";

fn mapping() -> Mapping {
    Mapping::parse(
        "dataset: loans\nsource: loans\nfields:\n  \
         Documento: { column: NumDoc, type: text, roles: [entity] }\n  \
         Monto: { column: Valor, type: number }\n",
    )
    .unwrap()
}

fn columns() -> BTreeMap<String, LayerColumns> {
    let bronze = [
        ("numdoc".to_string(), "varchar(20)".to_string()),
        ("valor".to_string(), "decimal(12,2)".to_string()),
        ("viejo".to_string(), "varchar".to_string()),
        ("cut".to_string(), "date".to_string()),
        ("_load".to_string(), "varchar".to_string()),
    ];
    let silver = [
        ("documento".to_string(), "varchar".to_string()),
        ("campo_retirado".to_string(), "varchar".to_string()),
        ("_entity_key".to_string(), "varchar".to_string()),
        ("_mapping".to_string(), "varchar".to_string()),
    ];
    BTreeMap::from([(
        "loans".to_string(),
        LayerColumns::of(&mapping(), &bronze, &silver),
    )])
}

fn run(personal: &[&str]) -> ConsoleRun {
    ConsoleRun {
        target: TARGET.into(),
        datasets: vec!["loans".into(), "savings".into()],
        personal: personal.iter().map(|d| (*d).to_string()).collect(),
    }
}

fn names(g: &Grant) -> Vec<String> {
    g.masked.iter().map(|m| m.column.to_lowercase()).collect()
}

#[test]
fn without_the_permission_every_source_column_is_masked() {
    let g = console_grants(&[run(&[])], &["run_summary"], &columns());
    let layer = |ns: &str| g.iter().find(|g| g.namespace == ns).unwrap();
    let bronze = layer("loans_bronze");
    // What the extract read back, with its type, and what the mapping
    // reads; the cut and the load are the platform's.
    assert_eq!(names(bronze), ["numdoc", "valor", "viejo"]);
    assert_eq!(bronze.masked[0].ty.as_deref(), Some("varchar(20)"));
    let silver = layer("loans_silver");
    assert_eq!(
        names(silver),
        ["documento", "campo_retirado", "_entity_key", "monto"]
    );
    assert_eq!(silver.masked[3].ty.as_deref(), Some("double"));
    // `savings` has no known columns (no mapping): its layers not granted,
    // its gold rows still.
    assert!(!g.iter().any(|g| g.namespace.starts_with("savings_")));
    let gold = g.iter().find(|g| g.namespace == GOLD).unwrap();
    assert_eq!(gold.rows.as_ref().unwrap().values, ["loans", "savings"]);
    assert!(gold.masked.is_empty());
}

#[test]
fn with_the_permission_nothing_is_masked() {
    let g = console_grants(&[run(&["loans", "savings"])], &["run_summary"], &columns());
    assert!(g.iter().all(|g| g.masked.is_empty()));
    let spaces: Vec<&str> = g.iter().map(|g| g.namespace.as_str()).collect();
    assert_eq!(
        spaces,
        [
            "loans_bronze",
            "loans_silver",
            "savings_bronze",
            "savings_silver",
            GOLD
        ]
    );
}

#[test]
fn the_grant_serializes_its_masks_and_only_when_it_has_some() {
    let g = console_grants(&[run(&[])], &["run_summary"], &columns());
    let json = serde_json::to_value(&g).unwrap();
    assert_eq!(
        json[0]["masked"][0],
        serde_json::json!({"column": "numdoc", "type": "varchar(20)"})
    );
    let gold = json
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["namespace"] == GOLD)
        .unwrap();
    assert!(gold.get("masked").is_none());
    // A column only the mapping names goes with no type.
    let only_mapped = LayerColumns::of(&mapping(), &[], &[]);
    let v = serde_json::to_value(&only_mapped.bronze[0]).unwrap();
    assert_eq!(v, serde_json::json!({"column": "NumDoc"}));
}

/// A small deterministic generator (xorshift): the property below over many
/// cases without a new dependency.
struct Gen(u64);

impl Gen {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn column(&mut self) -> String {
        let names = [
            "nit",
            "Nombre",
            "TOTINGRESOS",
            "fecha",
            "cut",
            "_load",
            "_mapping",
            "_deleted",
            "_entity_key",
            "_entity_key_normalized",
            "salario",
            "Correo",
            "ciudad",
        ];
        names[self.below(names.len())].to_string()
    }
}

/// For any datasets, columns and asker: every source column of a dataset
/// the asker may not see is masked in each layer granted, a layer granted
/// unmasked only when the asker sees the dataset, no platform column
/// masked, and none named twice.
#[test]
fn any_run_masks_exactly_the_source_columns_of_the_datasets_it_may_not_see() {
    let all = ["loans", "savings", "clients", "owners"];
    let mut g = Gen(0x2545_f491_4f6c_dd1d);
    for _ in 0..400 {
        let datasets: Vec<String> = all
            .iter()
            .filter(|_| g.below(3) > 0)
            .map(|d| (*d).to_string())
            .collect();
        let personal: Vec<String> = datasets
            .iter()
            .filter(|_| g.below(2) == 0)
            .cloned()
            .collect();
        let mut columns = BTreeMap::new();
        for d in &datasets {
            if g.below(5) == 0 {
                continue; // unknown: not granted
            }
            let mut layer = || -> Vec<Masked> {
                (0..g.below(6))
                    .map(|_| Masked {
                        column: g.column(),
                        ty: Some("varchar".into()),
                    })
                    .collect()
            };
            let bronze = layer();
            let silver = layer();
            columns.insert(d.clone(), LayerColumns { bronze, silver });
        }
        let r = ConsoleRun {
            target: TARGET.into(),
            datasets: datasets.clone(),
            personal: personal.clone(),
        };
        let grants = console_grants(&[r], &["run_summary"], &columns);
        for d in &datasets {
            let sees = personal.contains(d);
            for (i, ns) in namespaces(d).iter().enumerate() {
                let found: Vec<&Grant> = grants.iter().filter(|g| &g.namespace == ns).collect();
                assert!(found.len() <= 1);
                let Some(grant) = found.first() else {
                    // Not granted: never for whoever sees it.
                    assert!(!sees, "{d} {ns}");
                    continue;
                };
                if sees {
                    assert!(grant.masked.is_empty());
                    continue;
                }
                let known = &columns[d];
                let layer = if i == 0 { &known.bronze } else { &known.silver };
                let mut want: Vec<String> = layer
                    .iter()
                    .map(|m| m.column.to_lowercase())
                    .filter(|c| !PLATFORM_COLUMNS.contains(&c.as_str()))
                    .collect();
                want.sort();
                want.dedup();
                let mut got = names(grant);
                got.sort();
                assert_eq!(got, want, "{d} {ns}");
                assert!(
                    !got.is_empty(),
                    "a layer with nothing to mask is not granted"
                );
            }
        }
        // Never a mask on another place, never a dataset outside the run.
        for grant in &grants {
            assert!(grant.namespace == GOLD || grant.subject.ends_with(TARGET));
            if grant.namespace == GOLD {
                assert!(grant.masked.is_empty());
            } else {
                let d = grant.namespace.rsplit_once('_').unwrap().0;
                assert!(datasets.iter().any(|x| x == d));
            }
        }
    }
}

//! Chains left on the orchestrator's old flow (decision 0118): the ones
//! started before quality declared its processes and tasks, or while it fell
//! back to the old flow, count on none of its tasks, so a task's counts and
//! last run left out its earlier cuts. The orchestrator lists them with
//! their steps' kinds and the dataset, source and cut they name; quality
//! claims each it can tell the task of without doubt ([`claim`]) and the
//! orchestrator moves the chain and its runs there.
//!
//! A chain is claimed when every step finds its task as a job of today
//! would ([`Topology::task_for_job`]) and the steps agree: one dataset's
//! task (a cut's catalog step is part of that cut), or one task for every
//! step. A step naming a dataset the catalog no longer maps (deleted, or
//! renamed) leaves its chain where it is: its source's listing would be a
//! guess.

use serde_json::{json, Map, Value};

use crate::orchestrator_flows::{labels_in, Routed, Topology};

/// Kinds that are a source's listing even when they name a dataset.
const LISTING: &[&str] = &["catalog", crate::source_tables::KIND];

/// Kinds that make a dataset's chain a cut.
const CUT: &[&str] = &["extract", "evaluate"];

fn text<'a>(step: &'a Value, name: &str) -> Option<&'a str> {
    step.get(name).and_then(Value::as_str)
}

/// The task a stray chain belongs to and the labels it gets, or `None`
/// when that is not certain. `steps` as the orchestrator lists them:
/// `[{"kind", "dataset"?, "source"?, "cut"?}]`.
#[must_use]
pub fn claim(topology: &Topology, steps: &[Value]) -> Option<(String, Map<String, Value>)> {
    let mut keys = Vec::with_capacity(steps.len());
    for step in steps {
        let kind = text(step, "kind")?;
        let dataset = text(step, "dataset");
        let mut parameters = Map::new();
        for name in ["source", "cut"] {
            if let Some(v) = text(step, name) {
                parameters.insert(name.into(), json!(v));
            }
        }
        let Routed::Task(key) = topology.task_for_job(kind, dataset, &Value::Object(parameters))
        else {
            return None;
        };
        let guessed = dataset.is_some() && !LISTING.contains(&kind) && key.starts_with("listing:");
        if guessed {
            return None;
        }
        keys.push((key, step));
    }
    let datasets: Vec<&(String, &Value)> = keys
        .iter()
        .filter(|(k, _)| k.starts_with("dataset:"))
        .collect();
    let (key, step) = match datasets.first() {
        Some(first) => {
            if datasets.iter().any(|(k, _)| *k != first.0) {
                return None;
            }
            (first.0.clone(), first.1)
        }
        None => {
            let first = keys.first()?;
            if keys.iter().any(|(k, _)| *k != first.0) {
                return None;
            }
            (first.0.clone(), first.1)
        }
    };
    let cut = !datasets.is_empty()
        && steps
            .iter()
            .any(|s| text(s, "kind").is_some_and(|k| CUT.contains(&k)));
    let kind = if cut { "cut" } else { text(step, "kind")? };
    let mut parameters = Map::new();
    for name in ["source", "cut"] {
        let named = steps
            .iter()
            .find_map(|s| (text(s, "dataset") == text(step, "dataset")).then(|| text(s, name))?);
        if let Some(v) = named.or_else(|| text(step, name)) {
            parameters.insert(name.into(), json!(v));
        }
    }
    let labels = labels_in(
        Some(topology),
        kind,
        text(step, "dataset"),
        &Value::Object(parameters),
    );
    Some((key, labels))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orchestrator_flows::MappedDataset;

    fn topology() -> Topology {
        Topology::new(
            &["erp".into()],
            &[MappedDataset {
                dataset: "clients".into(),
                source: Some("erp".into()),
                references: vec![],
            }],
            &[],
        )
    }

    fn key(steps: Value) -> Option<String> {
        claim(&topology(), steps.as_array().unwrap()).map(|(k, _)| k)
    }

    #[test]
    fn a_cut_with_its_catalog_step_is_its_datasets() {
        let steps = json!([
            {"kind": "catalog", "source": "erp"},
            {"kind": "prepare", "dataset": "clients", "cut": "2026-12-24", "source": "erp"},
            {"kind": "extract", "dataset": "clients", "cut": "2026-12-24", "source": "erp"},
            {"kind": "evaluate", "dataset": "clients", "cut": "2026-12-24"}
        ]);
        let (k, labels) = claim(&topology(), steps.as_array().unwrap()).unwrap();
        assert_eq!(k, "dataset:clients");
        assert_eq!(
            Value::Object(labels),
            json!({"kind": "cut", "dataset": "clients", "cut": "2026-12-24", "source": "erp"})
        );
    }

    #[test]
    fn listings_and_platform_jobs_find_their_task() {
        assert_eq!(
            key(json!([{"kind": "catalog", "source": "erp"}, {"kind": "tables", "source": "erp"}])),
            Some("listing:erp".into())
        );
        assert_eq!(
            key(json!([{"kind": "install"}])),
            Some("platform:install".into())
        );
        assert_eq!(
            key(json!([{"kind": "query"}])),
            Some("platform:console".into())
        );
        let (_, labels) = claim(
            &topology(),
            json!([{"kind": "dataset_dashboard", "dataset": "clients"}])
                .as_array()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(labels["kind"], "dataset_dashboard");
        assert_eq!(labels["source"], "erp");
    }

    #[test]
    fn what_is_not_certain_stays() {
        // A dataset no longer mapped: its source's listing would be a guess.
        assert_eq!(
            key(json!([{"kind": "extract", "dataset": "gone", "source": "erp"}])),
            None
        );
        // A source no longer there.
        assert_eq!(key(json!([{"kind": "tables", "source": "old"}])), None);
        // Two tasks with no dataset to settle it.
        assert_eq!(
            key(json!([{"kind": "install"}, {"kind": "tables", "source": "erp"}])),
            None
        );
        assert_eq!(key(json!([])), None);
        assert_eq!(key(json!([{"dataset": "clients"}])), None, "no kind");
    }
}

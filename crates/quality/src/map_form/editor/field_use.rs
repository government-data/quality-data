//! Who uses a field, before it is removed from the mapping (decision
//! 0111, point 3): what refuses the removal (`field_in_use`) and what goes
//! with it (`rules_use_field`: this dataset's own rules and measures).

use std::collections::BTreeMap;

use quality_rules::model::RulesFile;

use crate::mapping::Mapping;

/// What stops `field` of `dataset` from being removed, each named:
/// `key`, `load_window`, `load_field`, `load_version`,
/// `reference:<other dataset>`.
pub fn blockers(
    dataset: &str,
    mapping: &Mapping,
    field: &str,
    others: &BTreeMap<String, RulesFile>,
) -> Vec<String> {
    let mut out = Vec::new();
    if mapping.key.iter().any(|k| k == field) {
        out.push("key".into());
    }
    if let Some(from) = &mapping.from {
        let from = &from.value;
        if from.window.as_ref().is_some_and(|w| w.field == field) {
            out.push("load_window".into());
        }
        if let Some(load) = &from.load {
            if load.field.as_deref() == Some(field) {
                out.push("load_field".into());
            }
            if load.version.as_deref() == Some(field) {
                out.push("load_version".into());
            }
        }
    }
    for (other, file) in others {
        let reads = file
            .references
            .values()
            .any(|r| r.dataset.value == dataset && r.key.value == field);
        if reads {
            out.push(format!("reference:{other}"));
        }
    }
    out
}

/// This dataset's own rules naming `field`, `file: id`, and whether its
/// measures do: they are removed with it.
pub fn own_uses(parsed: &BTreeMap<String, RulesFile>, field: &str) -> Vec<String> {
    let mut out: Vec<String> = super::read::field_rules(parsed, field)
        .into_iter()
        .map(|r| format!("{}: {}", r.file, r.id))
        .collect();
    let measures = parsed
        .get(quality_rules::model::GLOBAL_FILE)
        .and_then(|f| f.measures.as_ref())
        .map(|m| &m.value);
    if !super::read::field_measures(measures, field).is_empty() {
        out.push(format!("{}: measures", quality_rules::model::GLOBAL_FILE));
    }
    out
}

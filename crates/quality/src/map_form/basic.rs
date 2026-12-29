//! The basic rules of a mapped dataset (the user, 2026-12-28: "como mínimo
//! todos los campos mapeados deben tener las reglas básicas"): per mapped
//! field, the validations the map form proposes for it from the catalog of
//! dimensions (`MAP-<Field>-<check>`, decision 0111), added to its own
//! file when the dataset lacks them. Pure: files in, files out.
//!
//! - A field is proposed for as the mapped dataset's form proposes it
//!   ([`super::editor::read::proposed_for`]): its column and silver type,
//!   whether it is in the key and allows negatives.
//! - A validation is left out when a rule of any file of the dataset
//!   already names the field with its id or with the same check (a
//!   hand-written `required` on the field is its completeness already),
//!   or when lint says another rule checks the same (QR020: one extending
//!   a named rule, say).
//! - A rules file it changes is written formatted (decision 0117) and
//!   linted against the mapping; a validation that would add a lint error
//!   is not written and is named in [`Basic::skipped`].
//!
//! Nothing else is touched: measures stay as written (an entity's
//! indicator is its own choice, core decision 0104), and so do the
//! mapping and every rule already there.

use std::collections::BTreeMap;

use quality_dimensions::Catalog;
pub use quality_dimensions::ENTITY_FILE;
pub use quality_map_writer::DatasetFiles;
use quality_map_writer::{Change, PatternTexts, RuleContext};
use quality_rules::lint::Severity;
use quality_rules::model::{RulesFile, GLOBAL_FILE};

use super::editor::read::{facts_of, proposed_for};
use crate::mapping::Mapping;
use crate::proposal::RULES_LANGUAGE;

/// The catalog the map form proposes from: quality's defaults with the
/// entity's `catalog/dimensions.yaml` over them, if given.
pub fn catalog(entity_yaml: Option<&str>) -> Result<Catalog, String> {
    quality_dimensions::load(entity_yaml).map_err(|e| e.to_string())
}

/// A validation written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Added {
    pub field: String,
    pub id: String,
    pub check: String,
}

/// A validation not written: what lint said of it (`CODE`, by file).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skipped {
    pub field: String,
    pub id: String,
    pub errors: Vec<String>,
}

/// A dataset's files with its basic rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Basic {
    pub files: DatasetFiles,
    pub added: Vec<Added>,
    pub skipped: Vec<Skipped>,
    /// Mapped fields no rule of the dataset names, even after.
    pub uncovered: Vec<String>,
    /// Mapped fields.
    pub fields: usize,
    /// Mapped fields some rule named before.
    pub covered_before: usize,
}

/// `files` (`dataset`'s mapping and rules) with every mapped field's basic
/// rules; an error when the mapping does not read.
pub fn basic_rules(
    dataset: &str,
    files: &DatasetFiles,
    catalog: &Catalog,
    patterns: &PatternTexts,
) -> Result<Basic, String> {
    let mapping = Mapping::parse(&files.mapping).map_err(|e| format!("mapping: {e:?}"))?;
    let schema = mapping.schema();
    let ctx = RuleContext {
        catalog,
        language: RULES_LANGUAGE,
        patterns,
    };
    let mut cur = files.clone();
    let mut added = Vec::new();
    let mut skipped = Vec::new();
    let covered_before = mapping
        .fields
        .keys()
        .filter(|f| !named(&parsed(&cur), f).is_empty())
        .count();
    for (name, f) in &mapping.fields {
        let f = &f.value;
        let flags = (mapping.key.contains(name), f.negatives);
        let Some(p) = proposed_for(facts_of(f, None), name, flags, catalog) else {
            continue;
        };
        for v in &p.validations {
            let check = v.spec.check.pattern().name().to_string();
            let have = named(&parsed(&cur), name);
            if have
                .iter()
                .any(|(id, c)| *id == v.id || c.as_deref() == Some(&check))
            {
                continue;
            }
            let change = Change::AddRule {
                field: name.clone(),
                validation: v.clone(),
            };
            let mut next = quality_map_writer::apply(dataset, &cur, &[change], ctx)
                .map_err(|e| e.to_string())?;
            let globals = next.rules.get(GLOBAL_FILE).cloned();
            let mut errors = Vec::new();
            for (file, text) in next.rules.iter_mut() {
                if cur.rules.get(file) == Some(text) {
                    continue;
                }
                *text = crate::rules_format::formatted(text);
                let lint = |yaml: &str| {
                    errors_of(crate::rules_api::linted(
                        yaml,
                        &schema,
                        Some(file),
                        globals.as_deref(),
                    ))
                };
                let old = cur.rules.get(file).map(|t| lint(t)).unwrap_or_default();
                errors.extend(
                    lint(text)
                        .into_iter()
                        .filter(|e| !old.contains(e))
                        .map(|e| format!("{file}: {e}")),
                );
            }
            if errors
                .iter()
                .any(|e| e.contains(&format!(": {SAME_CHECK} ")))
            {
                // Another rule (one extending a named rule, say) checks
                // the same already.
                continue;
            }
            if errors.is_empty() {
                cur = next;
                added.push(Added {
                    field: name.clone(),
                    id: v.id.clone(),
                    check,
                });
            } else {
                skipped.push(Skipped {
                    field: name.clone(),
                    id: v.id.clone(),
                    errors,
                });
            }
        }
    }
    let after = parsed(&cur);
    let uncovered = mapping
        .fields
        .keys()
        .filter(|f| named(&after, f).is_empty())
        .cloned()
        .collect();
    Ok(Basic {
        files: cur,
        added,
        skipped,
        uncovered,
        fields: mapping.fields.len(),
        covered_before,
    })
}

fn parsed(files: &DatasetFiles) -> BTreeMap<String, RulesFile> {
    files
        .rules
        .iter()
        .filter_map(|(f, y)| quality_rules::model::parse(y).ok().map(|p| (f.clone(), p)))
        .collect()
}

/// Every rule naming `field`: its id and check.
fn named(parsed: &BTreeMap<String, RulesFile>, field: &str) -> Vec<(String, Option<String>)> {
    parsed
        .values()
        .flat_map(|f| &f.rules)
        .filter(|r| {
            r.field
                .as_ref()
                .is_some_and(|x| x.value.names().contains(&field))
        })
        .map(|r| {
            (
                r.id.value.clone(),
                r.check.as_ref().map(|c| c.value.name().to_string()),
            )
        })
        .collect()
}

/// Lint's warning that two rules check the same (each failure counted
/// twice): the validation is there already.
const SAME_CHECK: &str = "QR020";

/// A lint report's errors and its [`SAME_CHECK`] warnings, `CODE [rule]`.
fn errors_of(report: quality_rules::lint::Report) -> Vec<String> {
    report
        .findings
        .iter()
        .filter(|f| f.severity() == Severity::Error || f.code.id() == SAME_CHECK)
        .map(|f| {
            let rule = f
                .rule
                .as_deref()
                .map(|r| format!(" {r}"))
                .unwrap_or_default();
            format!("{}{rule}", f.code.id())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAPPING: &str = "dataset: personas\n\
        source: personas\n\
        from: { source: s, table: dbo.Personas }\n\
        key: [Nit]\n\
        fields:\n  \
          Nit: { column: nit, type: text }\n  \
          Correo: { column: correo, type: text }\n  \
          Nota: { column: nota, type: text }\n";

    const GLOBAL: &str =
        "dataset: personas\nlists: {}\nderived: {}\nmeasures: {}\nreferences: {}\nnamed: {}\n";

    fn files(extra: &[(&str, &str)]) -> DatasetFiles {
        let mut rules = BTreeMap::from([(GLOBAL_FILE.to_string(), GLOBAL.to_string())]);
        for (f, t) in extra {
            rules.insert((*f).to_string(), (*t).to_string());
        }
        DatasetFiles {
            mapping: MAPPING.to_string(),
            rules,
        }
    }

    fn run(f: &DatasetFiles) -> Basic {
        let catalog = quality_dimensions::defaults();
        let texts = crate::proposal::Patterns::default().texts();
        basic_rules("personas", f, &catalog, &texts).unwrap()
    }

    #[test]
    fn every_field_gets_what_the_form_proposes_and_a_second_run_adds_nothing() {
        let first = run(&files(&[]));
        assert!(first.added.iter().any(|a| a.id == "MAP-Nit-required"));
        assert!(first.added.iter().any(|a| a.id == "MAP-Nit-unique"));
        assert!(first.skipped.is_empty(), "{:?}", first.skipped);
        assert_eq!(first.covered_before, 0);
        let again = run(&first.files);
        assert!(again.added.is_empty());
        assert_eq!(again.files, first.files);
    }

    #[test]
    fn a_rule_with_the_same_check_on_the_field_is_kept_and_not_doubled() {
        let own = "dataset: personas\nrules:\n  - id: P-1\n    field: Nit\n    check: required\n    severity: major\n    alert: Sin documento\n";
        let out = run(&files(&[("Nit.yaml", own)]));
        assert!(!out.added.iter().any(|a| a.id == "MAP-Nit-required"));
        assert!(out.files.rules["Nit.yaml"].contains("P-1"));
        assert!(out.files.rules["Nit.yaml"].contains("MAP-Nit-unique"));
        assert_eq!(out.covered_before, 1);
    }

    #[test]
    fn a_rule_extending_a_named_check_counts_as_the_same() {
        let global = GLOBAL.replace(
            "named: {}",
            "named:\n  vacio: { check: required, severity: major, alert: Vacío }",
        );
        let own = "dataset: personas\nrules:\n  - id: P-2\n    field: Nit\n    extends: vacio\n";
        let mut f = files(&[("Nit.yaml", own)]);
        f.rules.insert(GLOBAL_FILE.to_string(), global);
        let out = run(&f);
        assert!(
            !out.added.iter().any(|a| a.id == "MAP-Nit-required"),
            "{:?}",
            out.added
        );
        assert!(out.skipped.is_empty(), "{:?}", out.skipped);
    }

    #[test]
    fn a_field_the_catalog_proposes_no_check_for_is_named_uncovered() {
        let out = run(&files(&[]));
        assert_eq!(out.fields, 3);
        assert!(out.uncovered.contains(&"Nota".to_string()));
    }
}

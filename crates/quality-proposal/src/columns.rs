//! Per column: its class, field and key, then its measure cells and
//! validations from the catalog's entries for its class and, when it is in
//! the key, for `key`.

use quality_columns::{classify, field_name, ColumnClass, ColumnFacts, ColumnName};
use quality_dimensions::{Catalog, Condition, Target};
use quality_rules_model::Severity;

use crate::options::Options;
use crate::output::{ColumnProposal, MeasureCell, Validation};

/// The least share of distinct values among the filled ones for a sampled
/// document to be offered as the key.
const KEY_DISTINCT: f64 = 0.99;

/// Every column classified, with its field and whether it is in the key.
pub(crate) fn classify_all(columns: &[ColumnFacts], options: &Options) -> Vec<ColumnProposal> {
    let mut out: Vec<ColumnProposal> = columns
        .iter()
        .map(|facts| {
            let c = classify(facts);
            ColumnProposal {
                column: facts.name.clone(),
                field: field_name(&facts.name),
                class: c.class,
                silver: c.silver,
                semantic: c.semantic,
                expires: c.expires,
                secondary: c.secondary,
                key_candidate: key_candidate(facts, c.class, c.secondary),
                in_key: false,
                negatives: c.class == ColumnClass::Amount
                    && options.negatives.contains(&facts.name),
                roles: Vec::new(),
                measures: Vec::new(),
                validations: Vec::new(),
            }
        })
        .collect();
    match &options.key {
        Some(key) => out
            .iter_mut()
            .for_each(|c| c.in_key = key.contains(&c.column)),
        None => {
            let declared: Vec<bool> = columns.iter().map(|f| f.primary_key).collect();
            if declared.iter().any(|d| *d) {
                out.iter_mut().zip(declared).for_each(|(c, d)| c.in_key = d);
            } else if let Some(first) = out
                .iter_mut()
                .filter(|c| c.key_candidate)
                // A document first, then an identifier (`AsientoId`).
                .min_by_key(|c| c.class != ColumnClass::Document)
            {
                first.in_key = true;
            }
        }
    }
    out
}

/// Declared a primary key, or (Trino reports no primary key) a document
/// of the holder whose sample is as varied as it is filled, or an
/// identifier (`Id`, `AsientoId`, `IdCliente`, `CodX`) never empty in the
/// sample, not nullable and with no repeated value.
fn key_candidate(facts: &ColumnFacts, class: ColumnClass, secondary: bool) -> bool {
    let varied = |s: &quality_columns::Sample| {
        s.filled() > 0 && s.distinct as f64 >= s.filled() as f64 * KEY_DISTINCT
    };
    facts.primary_key
        || (class == ColumnClass::Document
            && !secondary
            && facts.sample.as_ref().is_some_and(varied))
        || (identifier(&facts.name)
            && !facts.nullable
            && facts
                .sample
                .as_ref()
                .is_some_and(|s| s.rows > 1 && s.empty == 0 && s.distinct == s.rows))
}

/// Its name says it identifies the record: `id` at either end of the
/// folded name (engines may lowercase `AsientoId` to `asientoid`), or a
/// code part.
fn identifier(name: &str) -> bool {
    let n = ColumnName::new(name);
    n.folded.starts_with("id") || n.folded.ends_with("id") || n.has_part(&["cod", "codigo", "code"])
}

/// The column's measure cells and validations, from the catalog.
pub(crate) fn cells_and_validations(c: &mut ColumnProposal, catalog: &Catalog) {
    let mut targets = vec![Target::Class(c.class)];
    if c.in_key {
        targets.push(Target::Key);
    }
    for target in targets {
        for entry in catalog.for_target(target) {
            if let Some(spec) = &entry.measure {
                if !table_level(entry.dimension)
                    && !c.measures.iter().any(|m| m.dimension == entry.dimension)
                {
                    c.measures.push(MeasureCell {
                        dimension: entry.dimension,
                        spec: spec.clone(),
                    });
                }
            }
            let Some(v) = &entry.validation else { continue };
            if v.unless == Some(Condition::Negatives) && c.negatives {
                continue;
            }
            let validation = Validation {
                id: crate::output::validation_id(&c.field, v.check.pattern()),
                dimension: entry.dimension,
                spec: v.clone(),
            };
            match c.validations.iter_mut().find(|x| x.id == validation.id) {
                Some(x) if rank(v.severity) > rank(x.spec.severity) => *x = validation,
                Some(_) => {}
                None => c.validations.push(validation),
            }
        }
    }
}

/// Accuracy and timeliness are proposed per table, not per field.
fn table_level(d: quality_rules_model::Dimension) -> bool {
    use quality_rules_model::Dimension as D;
    matches!(d, D::Accuracy | D::Timeliness | D::Consistency)
}

fn rank(s: Severity) -> u8 {
    match s {
        Severity::Blocking => 3,
        Severity::Major => 2,
        Severity::Minor => 1,
    }
}

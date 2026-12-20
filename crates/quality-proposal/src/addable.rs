//! What a person may add to a column beyond what was proposed (the user,
//! 2026-12-19: "elegir o eliminar dimensiones al momento de mapear"): per
//! dimension of the catalog, the cell it writes and the validations that
//! come with it, read from the catalog as the proposal reads them; or why
//! that dimension cannot be written for one field.
//!
//! - Completeness and uniqueness: the entry for the column's class, else
//!   the key's, else the bare cell.
//! - Validity needs a kind: the class's own entry when it has one, else
//!   one option per kind the catalog proposes for a column of the same
//!   silver type (a date's range, a number's kind, a text's document,
//!   name, phone or e-mail), each with that entry's validation.
//! - Timeliness lists the field under the table's update date: only when
//!   the table has one, never on the date itself.
//! - Accuracy (an income and expenses pair) and consistency (`A = B + C`)
//!   are no cell of one field: never offered here.

use quality_columns::{ColumnClass, SilverType};
use quality_dimensions::{Catalog, Condition, MeasureSpec, Proposed, Target, DIMENSIONS};
use quality_rules_model::{Dimension, ValidityKind};

use crate::output::{validation_id, ColumnProposal, MeasureCell, Validation};

/// Why a dimension cannot be added to one field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unavailable {
    /// Accuracy: a pair of an income and an expenses amount.
    Pair,
    /// Consistency: a sum that must match, a hand rule.
    Expression,
    /// Timeliness: the table has no update date.
    NoDate,
    /// Validity: no kind of value fits the field's type.
    NoKind,
}

impl Unavailable {
    /// Its name on the wire.
    pub fn name(self) -> &'static str {
        match self {
            Self::Pair => "pair",
            Self::Expression => "expression",
            Self::NoDate => "no_date",
            Self::NoKind => "no_kind",
        }
    }
}

/// One way to add a dimension to a column, or why it cannot be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Addable {
    pub dimension: Dimension,
    /// The cell written; `None` when unavailable.
    pub cell: Option<MeasureCell>,
    pub validations: Vec<Validation>,
    pub unavailable: Option<Unavailable>,
}

impl Addable {
    /// Validity's kind, when it is validity.
    pub fn kind(&self) -> Option<ValidityKind> {
        match self.cell.as_ref().map(|c| &c.spec) {
            Some(MeasureSpec::Validity { kind, .. }) => Some(*kind),
            _ => None,
        }
    }

    fn off(dimension: Dimension, why: Unavailable) -> Self {
        Self {
            dimension,
            cell: None,
            validations: Vec::new(),
            unavailable: Some(why),
        }
    }
}

/// Every way to add each dimension to `c`, in the form's order;
/// `timeliness_date` is the table's update date field, if any.
pub fn addable(
    c: &ColumnProposal,
    catalog: &Catalog,
    timeliness_date: Option<&str>,
) -> Vec<Addable> {
    let mut out = Vec::new();
    for d in DIMENSIONS {
        match d {
            Dimension::Completeness | Dimension::Uniqueness => out.push(listed(c, catalog, d)),
            Dimension::Validity => out.extend(validity(c, catalog)),
            Dimension::Accuracy => out.push(Addable::off(d, Unavailable::Pair)),
            Dimension::Consistency => out.push(Addable::off(d, Unavailable::Expression)),
            Dimension::Timeliness => match timeliness_date {
                Some(date) if date == c.field => {}
                Some(_) => out.push(Addable {
                    dimension: d,
                    cell: Some(cell(d, MeasureSpec::Listed)),
                    validations: Vec::new(),
                    unavailable: None,
                }),
                None => out.push(Addable::off(d, Unavailable::NoDate)),
            },
        }
    }
    out
}

/// The option of `dimension` (validity of `kind`) for `c`, if it can be added.
pub fn find(all: &[Addable], dimension: Dimension, kind: Option<ValidityKind>) -> Option<&Addable> {
    all.iter()
        .filter(|a| a.dimension == dimension && a.cell.is_some())
        .find(|a| dimension != Dimension::Validity || kind.is_none() || a.kind() == kind)
}

fn cell(dimension: Dimension, spec: MeasureSpec) -> MeasureCell {
    MeasureCell { dimension, spec }
}

/// The entries `c`'s own targets have for `d`: its class, then the key's.
fn own<'a>(c: &ColumnProposal, catalog: &'a Catalog, d: Dimension) -> Vec<&'a Proposed> {
    [Target::Class(c.class), Target::Key]
        .into_iter()
        .filter(|t| *t != Target::Key || c.in_key || d == Dimension::Uniqueness)
        .filter_map(|t| catalog.entry(d, t))
        .collect()
}

/// A listed cell (completeness, uniqueness) with its entries' validations.
fn listed(c: &ColumnProposal, catalog: &Catalog, d: Dimension) -> Addable {
    let entries = own(c, catalog, d);
    let spec = entries
        .iter()
        .find_map(|e| e.measure.clone())
        .unwrap_or(MeasureSpec::Listed);
    Addable {
        dimension: d,
        cell: Some(cell(d, spec)),
        validations: validations(c, &entries),
        unavailable: None,
    }
}

fn validations(c: &ColumnProposal, entries: &[&Proposed]) -> Vec<Validation> {
    let mut out: Vec<Validation> = Vec::new();
    for e in entries {
        let Some(v) = &e.validation else { continue };
        if v.unless == Some(Condition::Negatives) && c.negatives {
            continue;
        }
        let id = validation_id(&c.field, v.check.pattern());
        if out.iter().any(|x| x.id == id) {
            continue;
        }
        out.push(Validation {
            id,
            dimension: e.dimension,
            spec: v.clone(),
        });
    }
    out
}

/// The kinds a column of `silver` may be checked as.
fn fits(silver: SilverType, kind: ValidityKind) -> bool {
    use ValidityKind as K;
    match silver {
        SilverType::Date => kind == K::Date,
        SilverType::Number => kind == K::Financial,
        SilverType::Text => matches!(kind, K::Document | K::Name | K::Phone | K::Email),
        SilverType::Boolean => false,
    }
}

/// Validity: the class's own entry, else one option per fitting kind.
fn validity(c: &ColumnProposal, catalog: &Catalog) -> Vec<Addable> {
    let d = Dimension::Validity;
    let with = |e: &Proposed| {
        e.measure.clone().map(|spec| Addable {
            dimension: d,
            cell: Some(cell(d, spec)),
            validations: validations(c, &[e]),
            unavailable: None,
        })
    };
    if let Some(own) = catalog.entry(d, Target::Class(c.class)).and_then(&with) {
        return vec![own];
    }
    let mut out: Vec<Addable> = Vec::new();
    // The class `date` before `birth_date`: a plain date's range first.
    let mut entries: Vec<&Proposed> = catalog
        .entries()
        .iter()
        .filter(|e| e.dimension == d)
        .collect();
    entries.sort_by_key(|e| e.target != Target::Class(ColumnClass::Date));
    for e in entries {
        let Some(a) = with(e) else { continue };
        let Some(kind) = a.kind() else { continue };
        if fits(c.silver, kind) && !out.iter().any(|x| x.kind() == Some(kind)) {
            out.push(a);
        }
    }
    if out.is_empty() {
        out.push(Addable::off(d, Unavailable::NoKind));
    }
    out
}

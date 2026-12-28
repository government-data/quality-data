//! A column's class from its name, declared type and sample (decision
//! 0111, point 2). The first test that holds wins, in this order: a
//! boolean, a declared date, the document's kind, contact, the document
//! number, a name, an amount, an owner code, a grouping code, a segment, a
//! date by its sample, a state, free text. Pure.

use crate::class::{ColumnClass, Semantic, SilverType};
use crate::facts::{ColumnFacts, Sample};
use crate::name::ColumnName;
use crate::words;

/// A share of the non-empty sampled values at least this big is what a
/// column is.
pub(crate) const MOSTLY: f64 = 0.95;
/// Longer than this, a text is free text.
pub(crate) const FREE_TEXT: u32 = 60;
/// The most distinct sampled values of a grouping code.
pub(crate) const GROUPING_MAX: u64 = 500;
/// The most distinct sampled values of a segment or a state.
pub(crate) const SEGMENT_MAX: u64 = 12;

/// What [`classify`] says of a column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Classified {
    pub class: ColumnClass,
    pub silver: SilverType,
    pub semantic: Option<Semantic>,
    /// Its value loses validity over time (decision 0057): contact,
    /// address, income, work.
    pub expires: bool,
    /// Its name says it is someone other than the record's holder (a
    /// reference, a relative, a partner, a counterparty): no identity role.
    pub secondary: bool,
}

/// The class of `column` and what goes with it.
pub fn classify(column: &ColumnFacts) -> Classified {
    let name = ColumnName::new(&column.name);
    let class = class_of(column, &name);
    let (silver, semantic) = types(class, column);
    Classified {
        class,
        silver,
        semantic,
        expires: name.contains_any(words::EXPIRES),
        secondary: name.has_part(words::SECONDARY_PART) || name.contains_any(words::SECONDARY),
    }
}

fn class_of(c: &ColumnFacts, name: &ColumnName) -> ColumnClass {
    let sample = c.sample.as_ref();
    let mostly = |n: fn(&Sample) -> u64| sample.is_some_and(|s| s.mostly(n(s), MOSTLY));
    if c.boolean() {
        return ColumnClass::Flag;
    }
    if c.temporal() {
        return date_class(name);
    }
    if name.contains_any(words::DOCUMENT_TYPE) {
        return ColumnClass::DocumentType;
    }
    if name.contains_any(words::EMAIL) || mostly(|s| s.looks.email) {
        return ColumnClass::Email;
    }
    if name.contains_any(words::MOBILE) || mostly(|s| s.looks.mobile) {
        return ColumnClass::Mobile;
    }
    if document(c, name) {
        return ColumnClass::Document;
    }
    if name.contains_any(words::NAME) {
        return ColumnClass::Name;
    }
    if c.numeric() && name.contains_any(words::AMOUNT) {
        return ColumnClass::Amount;
    }
    if let Some(class) = code_class(c, name) {
        return class;
    }
    if mostly(|s| s.looks.date) {
        return date_class(name);
    }
    if flag(c, name) {
        return ColumnClass::Flag;
    }
    if sample
        .and_then(|s| s.max_length)
        .is_some_and(|l| l > FREE_TEXT)
    {
        return ColumnClass::FreeText;
    }
    ColumnClass::Other
}

/// A birth date, an update date or another date, by name.
fn date_class(name: &ColumnName) -> ColumnClass {
    if name.contains_any(words::BIRTH) {
        ColumnClass::BirthDate
    } else if name.contains_any(words::UPDATED) {
        ColumnClass::Updated
    } else {
        ColumnClass::Date
    }
}

/// A document number: by name, or a sample of near-unique documents.
fn document(c: &ColumnFacts, name: &ColumnName) -> bool {
    let by_name = name.contains_any(words::DOCUMENT) || name.has_part(words::DOCUMENT_PART);
    let by_sample = c
        .sample
        .as_ref()
        .is_some_and(|s| s.mostly(s.looks.document, MOSTLY) && s.distinct * 10 >= s.filled() * 9);
    by_name || by_sample
}

/// An owner code or a grouping code, a segment: by name, never a name
/// column (`NomOficina`, `NombreAgencia`), and with few distinct values
/// when sampled. An owner word alone (`Asesor`) is a code only when its
/// name or its sample says so: it is often the owner's name.
fn code_class(c: &ColumnFacts, name: &ColumnName) -> Option<ColumnClass> {
    if name.has_part(words::NAME_PART) {
        return None;
    }
    let few = |max: u64| {
        c.sample
            .as_ref()
            .is_none_or(|s| s.distinct > 1 && s.distinct <= max && s.distinct < s.filled())
    };
    let code_like = name.has_part(words::CODE_PART)
        || c.numeric()
        || c.sample.as_ref().is_some_and(|s| {
            s.mostly(s.looks.number, MOSTLY) || s.mostly(s.looks.document, MOSTLY)
        });
    if name.contains_any(words::OWNER) && code_like && !name.contains_any(words::GROUPING) {
        return Some(ColumnClass::OwnerCode);
    }
    if name.contains_any(words::GROUPING) && few(GROUPING_MAX) {
        return Some(ColumnClass::GroupingCode);
    }
    if name.contains_any(words::SEGMENT) && few(SEGMENT_MAX) {
        return Some(ColumnClass::Segment);
    }
    None
}

/// A state or yes/no: by name with few values, or a sample of two flags.
fn flag(c: &ColumnFacts, name: &ColumnName) -> bool {
    if c.numeric() {
        return false;
    }
    match &c.sample {
        None => name.contains_any(words::FLAG),
        Some(s) => {
            (name.contains_any(words::FLAG) && s.distinct <= SEGMENT_MAX)
                || (s.distinct <= 2 && s.mostly(s.looks.flag, MOSTLY))
        }
    }
}

/// The silver and semantic types of a class.
fn types(class: ColumnClass, c: &ColumnFacts) -> (SilverType, Option<Semantic>) {
    use ColumnClass as C;
    match class {
        C::Document => (SilverType::Text, Some(Semantic::Document)),
        C::DocumentType | C::GroupingCode | C::OwnerCode | C::Segment => {
            (SilverType::Text, Some(Semantic::Code))
        }
        C::Name => (SilverType::Text, None),
        C::Email => (SilverType::Text, Some(Semantic::Email)),
        C::Mobile => (SilverType::Text, Some(Semantic::Mobile)),
        C::BirthDate | C::Updated | C::Date => (SilverType::Date, None),
        C::Amount => (SilverType::Number, Some(Semantic::Amount)),
        C::Flag if c.boolean() => (SilverType::Boolean, Some(Semantic::Flag)),
        C::Flag => (SilverType::Text, Some(Semantic::Flag)),
        C::FreeText => (SilverType::Text, Some(Semantic::FreeText)),
        C::Other if c.numeric() => (SilverType::Number, None),
        C::Other => {
            let code = c
                .sample
                .as_ref()
                .is_some_and(|s| s.filled() > 0 && s.distinct * 2 <= s.filled());
            (SilverType::Text, code.then_some(Semantic::Code))
        }
    }
}

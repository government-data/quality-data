//! The catalog's own words: targets, conditions, installation patterns,
//! languages, and the dimensions' and severities' names (English as the
//! rules write them, Spanish read too).

use quality_columns::ColumnClass;
use quality_rules_model::{Dimension, Severity};
use serde::{Deserialize, Deserializer};

/// The dimensions in the order the form shows them.
pub const DIMENSIONS: [Dimension; 6] = [
    Dimension::Completeness,
    Dimension::Validity,
    Dimension::Uniqueness,
    Dimension::Accuracy,
    Dimension::Consistency,
    Dimension::Timeliness,
];

/// What an entry applies to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Target {
    /// Every field of a class.
    Class(ColumnClass),
    /// The fields of the dataset's key, whatever their class.
    Key,
}

impl Target {
    /// Its name as the catalog writes it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Class(c) => c.name(),
            Self::Key => KEY,
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        if name == KEY {
            return Some(Self::Key);
        }
        ColumnClass::from_name(name).map(Self::Class)
    }
}

const KEY: &str = "key";

impl<'de> Deserialize<'de> for Target {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let name = String::deserialize(d)?;
        Self::from_name(&name).ok_or_else(|| {
            let known: Vec<&str> = ColumnClass::ALL.iter().map(|c| c.name()).collect();
            serde::de::Error::custom(format!(
                "unknown target `{name}`: key, {}",
                known.join(", ")
            ))
        })
    }
}

/// When a proposed validation is left out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Condition {
    /// The field "Allows negatives" (the mapping's `negatives: true`).
    Negatives,
}

/// An installation pattern (`QUALITY_SEMANTIC_PATTERNS`), by kind: the
/// writer puts the installation's expression in the rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PatternName {
    Email,
    Mobile,
    Document,
    Date,
    Number,
    Flag,
}

impl PatternName {
    /// Its name as the catalog writes it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Email => "email",
            Self::Mobile => "mobile",
            Self::Document => "document",
            Self::Date => "date",
            Self::Number => "number",
            Self::Flag => "flag",
        }
    }
}

/// The languages of the catalog's texts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    Es,
    En,
}

/// A severity as written: the rules' names or their Spanish ones.
pub(crate) fn severity_named(name: &str) -> Option<Severity> {
    match name {
        "blocking" | "bloqueante" => Some(Severity::Blocking),
        "major" | "mayor" => Some(Severity::Major),
        "minor" | "menor" => Some(Severity::Minor),
        _ => None,
    }
}

/// Reads an optional severity by [`severity_named`].
pub(crate) fn severity<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Severity>, D::Error> {
    let Some(name) = Option::<String>::deserialize(d)? else {
        return Ok(None);
    };
    severity_named(&name).map(Some).ok_or_else(|| {
        serde::de::Error::custom(format!(
            "unknown severity `{name}`: blocking, major, minor (bloqueante, mayor, menor)"
        ))
    })
}

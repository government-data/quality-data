//! The catalog as its YAML writes it: every key optional, an entry `~`
//! (removed by an entity's file). Read with serde; unknown keys refused
//! with their place.

use std::collections::BTreeMap;

use quality_rules_model::{NamedFormat, Pattern, Severity, Text, ValidityKind};
use serde::Deserialize;

use crate::vocab::{severity, Condition, PatternName, Target};
use crate::LoadError;

/// Each dimension's entries by target; `None`: removed.
pub type Section = BTreeMap<Target, Option<EntryFile>>;

/// A whole file.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogFile {
    #[serde(default, alias = "completitud")]
    pub completeness: Section,
    #[serde(default, alias = "validez")]
    pub validity: Section,
    #[serde(default, alias = "unicidad")]
    pub uniqueness: Section,
    #[serde(default, alias = "exactitud")]
    pub accuracy: Section,
    #[serde(default, alias = "consistencia")]
    pub consistency: Section,
    #[serde(default, alias = "oportunidad")]
    pub timeliness: Section,
    /// By check (`required`, `format`, …), the alert a rule written by hand
    /// is proposed (a name under `texts`); `None`: removed.
    #[serde(default)]
    pub alerts: BTreeMap<String, Option<String>>,
    /// Alerts and labels by name, in every language; `None`: removed.
    #[serde(default)]
    pub texts: BTreeMap<String, Option<TextFile>>,
}

/// One entry as written.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntryFile {
    #[serde(default = "yes")]
    pub measure: bool,
    pub kind: Option<ValidityKind>,
    pub check: Option<Pattern>,
    pub pattern: Option<PatternName>,
    pub named: Option<NamedFormat>,
    pub min: Option<Text>,
    pub max: Option<Text>,
    #[serde(default, deserialize_with = "severity")]
    pub severity: Option<Severity>,
    pub unless: Option<Condition>,
    pub alert: Option<String>,
    pub label: Option<String>,
    pub default_days: Option<u32>,
}

fn yes() -> bool {
    true
}

/// A text in each language.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextFile {
    pub es: String,
    pub en: String,
}

impl CatalogFile {
    /// The sections in [`crate::DIMENSIONS`]' order.
    pub fn sections(&self) -> [&Section; 6] {
        [
            &self.completeness,
            &self.validity,
            &self.uniqueness,
            &self.accuracy,
            &self.consistency,
            &self.timeliness,
        ]
    }

    pub(crate) fn sections_mut(&mut self) -> [&mut Section; 6] {
        [
            &mut self.completeness,
            &mut self.validity,
            &mut self.uniqueness,
            &mut self.accuracy,
            &mut self.consistency,
            &mut self.timeliness,
        ]
    }
}

/// Reads a catalog file. An empty file is an empty catalog.
pub fn parse(yaml: &str) -> Result<CatalogFile, LoadError> {
    if yaml.trim().is_empty() {
        return Ok(CatalogFile::default());
    }
    serde_saphyr::from_str(yaml).map_err(|e| LoadError::Parse {
        line: e.location().map(|l| l.line()),
        column: e.location().map(|l| l.column()),
        message: e.to_string().lines().next().unwrap_or_default().to_string(),
    })
}

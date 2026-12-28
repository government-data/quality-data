//! The checked catalog: what the proposal engine reads. Every entry here
//! holds together (a format has its pattern, a range its bounds, a
//! validation its severity and texts), so the engine never re-checks.

use std::collections::BTreeMap;

use quality_rules_model::{Dimension, NamedFormat, Pattern, Severity, ValidityKind};

use crate::vocab::{Condition, Language, PatternName, Target, DIMENSIONS};

/// The measure cell an entry proposes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MeasureSpec {
    /// The field in the dimension's list (completeness, uniqueness,
    /// accuracy's pairing, timeliness).
    Listed,
    /// Validity: the kind, and a date's range (`min`/`max`, a date or `:cut`).
    Validity {
        kind: ValidityKind,
        min: Option<String>,
        max: Option<String>,
    },
}

/// How a format validation reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormatSpec {
    /// The installation's pattern of this kind.
    Pattern(PatternName),
    /// A format the platform maintains.
    Named(NamedFormat),
}

/// The validation an entry proposes, by its pattern.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckSpec {
    Required,
    Unique,
    Format(FormatSpec),
    Range {
        min: Option<String>,
        max: Option<String>,
    },
}

impl CheckSpec {
    /// The rule's pattern.
    pub fn pattern(&self) -> Pattern {
        match self {
            Self::Required => Pattern::Required,
            Self::Unique => Pattern::Unique,
            Self::Format(_) => Pattern::Format,
            Self::Range { .. } => Pattern::Range,
        }
    }
}

/// A basic validation, as proposed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationSpec {
    pub check: CheckSpec,
    pub severity: Severity,
    pub unless: Option<Condition>,
    /// Names under the catalog's texts.
    pub alert: String,
    pub label: String,
}

/// One entry: a dimension and a target, and what is proposed for them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proposed {
    pub dimension: Dimension,
    pub target: Target,
    /// `None`: no measure cell (`measure: false`).
    pub measure: Option<MeasureSpec>,
    pub validation: Option<ValidationSpec>,
    /// Timeliness on the update date: the days a value lasts by default.
    pub default_days: Option<u32>,
}

/// A text in each language.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Localized {
    pub es: String,
    pub en: String,
}

/// The checked catalog.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Catalog {
    pub(crate) entries: Vec<Proposed>,
    pub(crate) texts: BTreeMap<String, Localized>,
    /// By check's name, the text name of the alert proposed for a rule.
    pub(crate) alerts: BTreeMap<String, String>,
}

impl Catalog {
    /// Every entry, by dimension in [`DIMENSIONS`]' order, then by target.
    pub fn entries(&self) -> &[Proposed] {
        &self.entries
    }

    /// The entries for `target`, in the same order.
    pub fn for_target(&self, target: Target) -> impl Iterator<Item = &Proposed> {
        self.entries.iter().filter(move |e| e.target == target)
    }

    /// The entry of `dimension` for `target`.
    pub fn entry(&self, dimension: Dimension, target: Target) -> Option<&Proposed> {
        self.entries
            .iter()
            .find(|e| e.dimension == dimension && e.target == target)
    }

    /// Whether `dimension` proposes anything for `target`.
    pub fn proposes(&self, dimension: Dimension, target: Target) -> bool {
        self.entry(dimension, target).is_some()
    }

    /// The text `name` in `language` (every name an entry uses exists).
    pub fn text(&self, name: &str, language: Language) -> Option<&str> {
        self.texts.get(name).map(|t| match language {
            Language::Es => t.es.as_str(),
            Language::En => t.en.as_str(),
        })
    }

    /// The alert proposed for a rule of `check` that has none (lint
    /// `QR021`), in `language`.
    pub fn alert_for(&self, check: Pattern, language: Language) -> Option<&str> {
        self.alerts
            .get(check.name())
            .and_then(|name| self.text(name, language))
    }

    /// Every check's proposed alert in `language`, by the check's name.
    pub fn alerts(&self, language: Language) -> BTreeMap<String, String> {
        self.alerts
            .iter()
            .filter_map(|(check, name)| {
                Some((check.clone(), self.text(name, language)?.to_string()))
            })
            .collect()
    }

    /// The dimensions in order, for listing.
    pub fn dimensions() -> [Dimension; 6] {
        DIMENSIONS
    }
}

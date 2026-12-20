//! The catalog of dimensions (decision 0111, layer a of the map form).
//!
//! Per quality dimension (completeness, validity, uniqueness, accuracy,
//! consistency, timeliness) and target (a class of column, or the
//! dataset's key), what the map form proposes: the measure cell and,
//! optionally, a basic validation with its parameters, severity, alert
//! and label. Quality ships the defaults ([`DEFAULT_YAML`], the file
//! `dimensions.default.yaml`); an entity overrides entries in its
//! configuration (`catalog/dimensions.yaml`, [`ENTITY_FILE`]): an entry
//! there replaces quality's, `~` removes it.
//!
//! The layers: [`file`] reads the YAML as written (raw, every key
//! optional), [`merge`] lays the entity's file over the defaults, and
//! [`check`] turns the result into a [`Catalog`] or the list of what is
//! wrong ([`Finding`]). Pure data: no IO, no knowledge of the files the
//! form writes nor of how a column is classified.

mod catalog;
mod check;
pub mod file;
mod merge;
mod vocab;

pub use catalog::{
    Catalog, CheckSpec, FormatSpec, Localized, MeasureSpec, Proposed, ValidationSpec,
};
pub use check::{check, Finding, PROPOSED_CHECKS};
pub use merge::merge;
pub use vocab::{Condition, Language, PatternName, Target, DIMENSIONS};

/// The defaults quality ships.
pub const DEFAULT_YAML: &str = include_str!("../dimensions.default.yaml");

/// Where an entity's configuration overrides them.
pub const ENTITY_FILE: &str = "catalog/dimensions.yaml";

/// Why a catalog could not be loaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadError {
    /// The YAML could not be read: where (`line`, `column`, 1-based) and why.
    Parse {
        line: Option<u64>,
        column: Option<u64>,
        message: String,
    },
    /// It reads, but some entries are wrong.
    Invalid(Vec<Finding>),
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Parse {
                line: Some(l),
                column: Some(c),
                message,
            } => write!(f, "{l}:{c}: {message}"),
            Self::Parse { message, .. } => f.write_str(message),
            Self::Invalid(findings) => {
                let all: Vec<String> = findings.iter().map(ToString::to_string).collect();
                f.write_str(&all.join("; "))
            }
        }
    }
}

impl std::error::Error for LoadError {}

/// The catalog quality ships, checked. It always loads (a test says so).
pub fn defaults() -> Catalog {
    load(None).expect("the shipped catalog of dimensions is valid")
}

/// The defaults with an entity's file over them, checked.
pub fn load(entity_yaml: Option<&str>) -> Result<Catalog, LoadError> {
    let base = file::parse(DEFAULT_YAML)?;
    let merged = match entity_yaml {
        Some(yaml) => merge(base, file::parse(yaml)?),
        None => base,
    };
    check(&merged).map_err(LoadError::Invalid)
}

/// An entity's file checked on its own merits and over the defaults, as
/// `qsdk config pack` and the configuration import do.
pub fn lint_entity(entity_yaml: &str) -> Result<(), LoadError> {
    load(Some(entity_yaml)).map(|_| ())
}

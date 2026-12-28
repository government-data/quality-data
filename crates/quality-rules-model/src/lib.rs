//! The rules' YAML of Government Data (decisions 0019, 0033): what a dataset
//! declares once and its rules, read with the place of every value. The
//! first stage of the rule language; `quality-rules-tree` and
//! `quality-rules-compile` build on it, and `quality-rules` gathers them.
//! Pure: it reads text and returns values.

mod at;
mod globals;
mod measures;
mod model;
mod rule;
mod shapes;

pub use at::{At, Position};
pub use globals::{repeats, with_globals, Unmerged, GLOBAL_FILE};
pub use measures::{
    Accuracy, Consistency, DateRange, FieldList, Measures, Scope, SetB, Timeliness, Uniqueness,
    Validity, ValidityKind, DEFAULT_DAYS,
};
pub use model::*;

/// The YAML could not be read: where and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    /// `None` when the reader could not place it.
    pub at: Option<Position>,
    pub message: String,
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.at {
            Some(at) => write!(f, "{}:{}: {}", at.line, at.column, self.message),
            None => f.write_str(&self.message),
        }
    }
}

impl std::error::Error for ParseError {}

/// Reads a rules file. Duplicate keys, unknown keys and values of the wrong
/// type are errors with their position; aliases are bounded, so a file
/// cannot expand without limit. A rule needs an id and a pattern, or a
/// named rule to take it from (decision 0045).
pub fn parse(yaml: &str) -> Result<RulesFile, ParseError> {
    let file: RulesFile = serde_saphyr::from_str(yaml).map_err(|e| ParseError {
        at: e.location().map(|l| Position {
            line: l.line(),
            column: l.column(),
        }),
        message: first_line(&e.to_string()),
    })?;
    globals::check_shape(&file)?;
    Ok(file)
}

/// Whether `yaml`, written as rules file `file`, leaves nothing to keep: a
/// rules file other than the table's global rules (a field's own file,
/// decision 0044) whose rules list is empty and that declares nothing
/// else. Such a file is removed rather
/// than written as `rules: []`. Text that does not parse is kept (the
/// checks refuse it on their own).
pub fn holds_nothing(file: &str, yaml: &str) -> bool {
    if file == GLOBAL_FILE {
        return false;
    }
    let Ok(f) = parse(yaml) else {
        return false;
    };
    f.rules.is_empty()
        && f.populations.is_empty()
        && f.lists.is_empty()
        && f.placeholders == Placeholders::default()
        && f.derived.is_empty()
        && f.references.is_empty()
        && f.tables.is_empty()
        && f.named.is_empty()
        && f.measures.is_none()
        && f.owners_dashboard.is_none()
}

/// The JSON Schema of a rules file, for editors (completion and errors).
pub fn json_schema() -> schemars::Schema {
    let mut schema = schemars::schema_for!(RulesFile);
    schema.insert("title".into(), "Government Data rules".into());
    schema
}

/// The reader's message without its source snippet: the caller shows its own.
fn first_line(message: &str) -> String {
    let line = message.lines().next().unwrap_or_default();
    // "error: line 6 column 10: invalid floating point" → the reason only.
    line.trim_start_matches("error: ")
        .split_once(": ")
        .filter(|(place, _)| place.starts_with("line "))
        .map_or(line, |(_, reason)| reason)
        .to_string()
}

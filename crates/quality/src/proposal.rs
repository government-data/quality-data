//! A map job's side of the form (decisions 0038 and 0111): the table's
//! profile as the job measured it (counts, never a value), turned into the
//! columns the form's layers read ([`facts`]), and the installation's
//! patterns, which both the profile and the proposed format rules use.
//! What is proposed lives in `quality-proposal`; how it is written, in
//! `quality-map-writer`; this module only adapts the job's words to theirs.

use quality_columns::{ColumnFacts, Sample};
use quality_dimensions::{Catalog, Language};
use quality_map_writer::{Change, DatasetFiles, PatternTexts, RuleContext, WriteError};
use quality_proposal::{Options, TableProposal};
use serde::{Deserialize, Serialize};

pub use quality_columns::{field_name, Looks};

/// The language the rules a map writes carry their alerts in: the
/// installation's, as its dashboards and e-mails (Spanish, ruling of
/// 2026-12-01).
pub const RULES_LANGUAGE: Language = Language::Es;

/// What a value must look like to count as each kind, as the profile
/// measures it and as the proposed format rules check it (anchored, 0033).
/// An installation sets its own (`QUALITY_SEMANTIC_PATTERNS`); the defaults
/// are Colombia's. A map job carries the ones it was queued with, so its
/// profile and its proposal use the same.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Patterns {
    pub email: String,
    /// Colombia: a 3 and nine digits.
    pub mobile: String,
    /// Colombia: a cédula or a NIT, five to twelve digits.
    pub document: String,
    pub date: String,
    pub number: String,
    pub flag: String,
}

impl Default for Patterns {
    fn default() -> Self {
        Self {
            email: r"[^@\s]+@[^@\s]+\.[A-Za-z]{2,}".into(),
            mobile: r"3\d{9}".into(),
            document: r"\d{5,12}".into(),
            date: r"\d{4}-\d{2}-\d{2}.*".into(),
            number: r"-?\d+([.,]\d+)?".into(),
            flag: r"(?i)(s|n|si|no|y|yes|true|false|0|1)".into(),
        }
    }
}

impl Patterns {
    /// Each pattern by its kind, in [`Looks`]' order.
    pub fn all(&self) -> [(&'static str, &str); 6] {
        [
            ("email", &self.email),
            ("mobile", &self.mobile),
            ("document", &self.document),
            ("date", &self.date),
            ("number", &self.number),
            ("flag", &self.flag),
        ]
    }

    /// The first kind whose pattern is empty or not one the engine takes:
    /// parsed as RE2's syntax in pure Rust (decision 0090, ruling 41), with
    /// what RE2 and RE2J lack (look-around, back-references) refused by
    /// the parser too.
    pub fn refused(&self) -> Option<&'static str> {
        self.all()
            .into_iter()
            .find(|(_, p)| p.trim().is_empty() || regex_syntax::Parser::new().parse(p).is_err())
            .map(|(kind, _)| kind)
    }

    /// The ones a map job was queued with, or the defaults.
    pub fn of_job(parameters: &serde_json::Value) -> Self {
        parameters
            .get("patterns")
            .and_then(|p| serde_json::from_value(p.clone()).ok())
            .unwrap_or_default()
    }

    /// As the writer takes them for the format rules it writes.
    pub fn texts(&self) -> PatternTexts {
        PatternTexts {
            email: self.email.clone(),
            mobile: self.mobile.clone(),
            document: self.document.clone(),
            date: self.date.clone(),
            number: self.number.clone(),
            flag: self.flag.clone(),
        }
    }
}

/// One column: its metadata and its sample's aggregates, as a map job
/// reports them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColumnProfile {
    pub name: String,
    /// As the engine reads it (`VARCHAR`, `INTEGER`, `DECIMAL(14,2)`…).
    pub declared_type: String,
    pub nullable: bool,
    pub primary_key: bool,
    /// Sampled values that are empty (`NULL`, or blank, decision 0033).
    pub empty: u64,
    pub distinct: u64,
    pub min_length: Option<u32>,
    pub max_length: Option<u32>,
    pub looks: Looks,
    /// Sampled values that are a key of the owners' directory (decision
    /// 0112): counted when the map was queued with the directory's keys
    /// (`owners_pattern`); none otherwise, and in profiles kept before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_keys: Option<u64>,
}

/// A table as a map job saw it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableProfile {
    /// The source's name, and the table as the source names it.
    pub source: String,
    pub table: String,
    pub row_estimate: Option<i64>,
    /// Rows in the sample.
    pub sampled: u64,
    pub columns: Vec<ColumnProfile>,
}

/// The profile's columns as the form's layers read them.
pub fn facts(profile: &TableProfile) -> Vec<ColumnFacts> {
    profile
        .columns
        .iter()
        .map(|c| ColumnFacts {
            name: c.name.clone(),
            declared_type: c.declared_type.clone(),
            nullable: c.nullable,
            primary_key: c.primary_key,
            sample: Some(Sample {
                rows: profile.sampled,
                empty: c.empty,
                distinct: c.distinct,
                min_length: c.min_length,
                max_length: c.max_length,
                looks: c.looks.clone(),
            }),
        })
        .collect()
}

/// A dataset's files, as a map publishes them: its mapping and its rules
/// files by name, the global rules first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proposal {
    pub mapping: String,
    pub rules: Vec<(String, String)>,
}

impl From<DatasetFiles> for Proposal {
    fn from(files: DatasetFiles) -> Self {
        let global = quality_rules::model::GLOBAL_FILE;
        let mut rules: Vec<(String, String)> = files.rules.into_iter().collect();
        rules.sort_by_key(|(file, _)| file != global);
        Self {
            mapping: files.mapping,
            rules,
        }
    }
}

/// What the form proposes for `profile`, with the choices so far.
pub fn proposed(profile: &TableProfile, catalog: &Catalog, options: &Options) -> TableProposal {
    quality_proposal::propose(&facts(profile), catalog, options)
}

/// The new dataset `dataset`'s files for the `accepted` proposal of the
/// table `profile` read, with `more` changes after it (descriptions, the
/// dashboard switch).
pub fn written(
    dataset: &str,
    profile: &TableProfile,
    accepted: &TableProposal,
    more: &[Change],
    (catalog, patterns): (&Catalog, &Patterns),
) -> Result<DatasetFiles, WriteError> {
    let texts = patterns.texts();
    let ctx = RuleContext {
        catalog,
        language: RULES_LANGUAGE,
        patterns: &texts,
    };
    let bronze = table_name(&profile.table);
    let start = DatasetFiles {
        mapping: quality_map_writer::mapping_start(
            dataset,
            &bronze,
            &profile.source,
            &profile.table,
        ),
        rules: [(
            quality_rules::model::GLOBAL_FILE.to_string(),
            quality_map_writer::global_skeleton(dataset),
        )]
        .into(),
    };
    let mut changes = quality_map_writer::changes_for(accepted);
    changes.extend_from_slice(more);
    quality_map_writer::apply(dataset, &start, &changes, ctx)
}

/// The dataset `dataset`'s files for `profile` with every default taken
/// as proposed.
pub fn propose(
    dataset: &str,
    profile: &TableProfile,
    patterns: &Patterns,
    catalog: &Catalog,
) -> Result<Proposal, WriteError> {
    let accepted = proposed(profile, catalog, &Options::default());
    written(dataset, profile, &accepted, &[], (catalog, patterns)).map(Proposal::from)
}

/// The bronze table's name: the source table's last part, lowercase.
pub(crate) fn table_name(table: &str) -> String {
    let last = table.rsplit('.').next().unwrap_or(table);
    last.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect()
}

#[cfg(test)]
mod pattern_tests {
    use super::Patterns;

    #[test]
    fn the_defaults_are_re2_and_broken_or_unsupported_patterns_are_refused() {
        assert_eq!(Patterns::default().refused(), None);
        for (bad, kind) in [
            ("(unclosed", "mobile"),
            (" ", "mobile"),
            (r"(\d)\1", "mobile"),
            (r"3(?=\d)", "mobile"),
        ] {
            let p = Patterns {
                mobile: bad.into(),
                ..Patterns::default()
            };
            assert_eq!(p.refused(), Some(kind), "{bad}");
        }
    }
}

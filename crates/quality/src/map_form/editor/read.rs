//! A mapped dataset as the form shows it (decision 0111, point 3): every
//! field as it is on `main` (never overwritten), and for each the
//! defaults it lacks as unchecked suggestions; the table's unmapped
//! columns with their defaults checked.

use std::collections::BTreeMap;

use quality_columns::ColumnFacts;
use quality_dimensions::Catalog;
use quality_proposal::{ColumnProposal, Options};
use quality_rules::model::{Dimension, Measures, RulesFile};
use serde::Serialize;
use utoipa::ToSchema;

use crate::governed::GovernedHere;
use crate::map_form::dto::{self, AddableOut, CellOut, ColumnOut, ValidationOut};
use crate::mapping::{FieldMapping, Kind, Mapping};

/// A rule of the dataset that names the field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct RuleOut {
    pub id: String,
    pub file: String,
    pub check: Option<String>,
    pub severity: Option<String>,
    pub dimension: Option<String>,
    pub alert: Option<String>,
    /// Written by a map (`origin: { process: map }`).
    pub from_map: bool,
    /// Its code as the file writes it once formatted (decision 0117).
    pub code: Option<String>,
}

/// What the defaults would add to a field, offered unchecked.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, ToSchema)]
pub struct SuggestionsOut {
    pub roles: Vec<String>,
    pub measures: Vec<CellOut>,
    pub validations: Vec<ValidationOut>,
}

/// A mapped field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct FieldOut {
    pub field: String,
    pub column: String,
    pub silver: String,
    pub semantic: Option<String>,
    pub description: Option<String>,
    pub in_key: bool,
    pub expires: bool,
    pub negatives: bool,
    pub negatives_option: bool,
    pub roles: Vec<String>,
    /// The dimensions whose measure lists it.
    pub measures: Vec<String>,
    pub rules: Vec<RuleOut>,
    pub suggestions: SuggestionsOut,
    /// Every dimension that may be added, from the catalog.
    pub addable: Vec<AddableOut>,
}

/// A column of the table no field reads, with its defaults.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct UnmappedOut {
    pub declared_type: String,
    pub proposal: ColumnOut,
}

/// The form for a mapped dataset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct MapFormOut {
    pub dataset: String,
    /// `main`'s commit the form read: a save names it (`expected`).
    pub commit: String,
    pub table: Option<String>,
    pub dashboard: bool,
    pub dashboard_title: String,
    pub key: Vec<String>,
    /// The dataset has a done cut: bronze keeps its types.
    pub type_locked: bool,
    pub fields: Vec<FieldOut>,
    pub unmapped: Vec<UnmappedOut>,
    pub governed: GovernedHere,
    pub may: MayOut,
}

/// What the caller may change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
pub struct MayOut {
    /// The mapping and the dashboard (`quality:ManageDatasets`).
    pub manage: bool,
    /// Validations and severities, as a draft (`quality:EditRules`).
    pub edit_rules: bool,
    /// Rules and measures straight on `main` (`quality:ApproveRules`).
    pub approve: bool,
}

/// The dataset's files on `main`, parsed.
#[derive(Debug)]
pub struct Current {
    pub dataset: String,
    pub commit: String,
    pub mapping_text: String,
    pub mapping: Mapping,
    pub rules: BTreeMap<String, String>,
    pub parsed: BTreeMap<String, RulesFile>,
    /// Each rule's code once its file is formatted, by file and id
    /// (decision 0117).
    pub codes: BTreeMap<(String, String), String>,
}

impl Current {
    /// The global rules' measures, if written.
    pub fn measures(&self) -> Option<&Measures> {
        self.parsed
            .get(quality_rules::model::GLOBAL_FILE)
            .and_then(|f| f.measures.as_ref())
            .map(|m| &m.value)
    }
}

/// The table's update date for timeliness, if written.
pub fn timeliness_date(m: Option<&Measures>) -> Option<String> {
    m?.timeliness
        .as_ref()?
        .value
        .date
        .as_ref()
        .map(|d| d.value.clone())
}

/// The dimensions whose measure lists `field`.
pub fn field_measures(m: Option<&Measures>, field: &str) -> Vec<Dimension> {
    let Some(m) = m else {
        return Vec::new();
    };
    let listed = |l: &Option<quality_rules::model::At<quality_rules::model::FieldList>>| {
        l.as_ref()
            .is_some_and(|l| l.value.entries().iter().any(|(n, _, _)| *n == field))
    };
    let mut out = Vec::new();
    if listed(&m.completeness) {
        out.push(Dimension::Completeness);
    }
    if m.validity.contains_key(field) {
        out.push(Dimension::Validity);
    }
    if m.uniqueness.contains_key(field) {
        out.push(Dimension::Uniqueness);
    }
    if m.accuracy
        .iter()
        .any(|a| a.value.income.value == field || a.value.expenses.value == field)
    {
        out.push(Dimension::Accuracy);
    }
    if m.consistency.contains_key(field) {
        out.push(Dimension::Consistency);
    }
    if m.timeliness.as_ref().is_some_and(|t| {
        t.value.fields.iter().any(|f| f.value == field)
            || t.value.date.as_ref().is_some_and(|d| d.value == field)
    }) {
        out.push(Dimension::Timeliness);
    }
    out
}

/// The rules of every file that name `field`.
pub fn field_rules(parsed: &BTreeMap<String, RulesFile>, field: &str) -> Vec<RuleOut> {
    let mut out = Vec::new();
    for (file, f) in parsed {
        for r in &f.rules {
            let names = r
                .field
                .as_ref()
                .is_some_and(|x| x.value.names().contains(&field));
            if !names {
                continue;
            }
            out.push(RuleOut {
                id: r.id.value.clone(),
                file: file.clone(),
                check: r.check.as_ref().map(|c| c.value.name().into()),
                severity: r.severity.as_ref().map(|s| s.value.name().into()),
                dimension: r.dimension.as_ref().map(|d| d.value.name().into()),
                alert: r.alert.as_ref().map(|a| a.value.clone()),
                from_map: r.origin.as_ref().is_some_and(|o| o.process == "map"),
                code: None,
            });
        }
    }
    out
}

/// The type the engine reads for a mapped field: the source's when listed,
/// else its silver type's.
pub fn facts_of(f: &FieldMapping, declared: Option<&str>) -> ColumnFacts {
    let fallback = match f.kind {
        Kind::Text => "VARCHAR",
        Kind::Number => "DOUBLE",
        Kind::Date => "DATE",
        Kind::Boolean => "BOOLEAN",
    };
    ColumnFacts::named(&f.column, declared.unwrap_or(fallback))
}

/// What the defaults would add to `have`: roles, cells and validations it
/// lacks, by name and id.
pub fn suggestions(
    proposed: &ColumnProposal,
    have: &FieldOut,
    shown: dto::Shown<'_>,
) -> SuggestionsOut {
    let column = dto::column(proposed, shown, None);
    SuggestionsOut {
        roles: column
            .roles
            .into_iter()
            .filter(|r| r.checked && !have.roles.contains(&r.role))
            .map(|r| r.role)
            .collect(),
        measures: column
            .measures
            .into_iter()
            .filter(|m| !have.measures.contains(&m.dimension))
            .collect(),
        validations: column
            .validations
            .into_iter()
            .filter(|v| !have.rules.iter().any(|r| r.id == v.id))
            .collect(),
    }
}

/// The engine's proposal for one column under the field name `field`,
/// in the key and allowing negatives or not as the mapping says.
pub fn proposed_for(
    facts: ColumnFacts,
    field: &str,
    (in_key, negatives): (bool, bool),
    catalog: &Catalog,
) -> Option<ColumnProposal> {
    let own = || [facts.name.clone()].into_iter();
    let options = Options {
        key: Some(if in_key { own().collect() } else { Vec::new() }),
        negatives: if negatives {
            own().collect()
        } else {
            Default::default()
        },
        owners: None,
    };
    let p = quality_proposal::propose(std::slice::from_ref(&facts), catalog, &options);
    p.columns.into_iter().next().map(|c| c.renamed(field))
}

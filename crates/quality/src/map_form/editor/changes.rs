//! A save's change set as the browser sends it (names only, decision
//! 0111) turned into the writer's changes. A suggested rule or cell is
//! found again in the server's own proposal for that column: the browser
//! names it, never writes it.

use std::collections::BTreeMap;

use quality_columns::{ColumnFacts, SilverType};
use quality_dimensions::{Catalog, MeasureSpec};
use quality_map_writer::{Change, NewField};
use quality_proposal::{ColumnProposal, MeasureCell, Validation};
use quality_rules::model::{Dimension, Severity, ValidityKind};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use utoipa::ToSchema;

/// One change of the form.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum ChangeIn {
    /// An unmapped column mapped, with what was kept of its defaults.
    AddField {
        column: String,
        description: Option<String>,
        #[serde(default)]
        roles: Vec<String>,
        #[serde(default)]
        measures: Vec<String>,
        #[serde(default)]
        validations: Vec<String>,
        #[serde(default)]
        negatives: bool,
        /// Validity's kind, when validity is added and several are offered.
        #[serde(default)]
        validity_kind: Option<String>,
    },
    Describe {
        field: String,
        text: Option<String>,
    },
    SetRoles {
        field: String,
        roles: Vec<String>,
    },
    SetType {
        field: String,
        silver: String,
    },
    SetNegatives {
        field: String,
        on: bool,
    },
    RemoveField {
        field: String,
    },
    SetKey {
        fields: Vec<String>,
    },
    SetDashboard {
        shown: bool,
    },
    /// A suggested validation of the field, by id.
    AddRule {
        field: String,
        id: String,
    },
    RemoveRule {
        file: String,
        id: String,
    },
    SetSeverity {
        file: String,
        id: String,
        severity: String,
    },
    /// A cell proposed or addable (decision 0111, the person's choice of
    /// dimensions), validity with its kind when several are offered.
    AddCell {
        field: String,
        dimension: String,
        #[serde(default)]
        kind: Option<String>,
    },
    RemoveCell {
        field: String,
        dimension: String,
    },
}

/// What a change touches, for who may save it and where it goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Touches {
    /// The mapping (fields, key, roles, type): `quality:ManageDatasets`, on `main`.
    Mapping,
    /// The dashboard switch: the mapping too.
    Dashboard,
    /// Rules or measures: live with `quality:ApproveRules`, else a draft.
    Rules,
    /// The mapping and its rules at once (a field added with its defaults,
    /// a field removed).
    Both,
}

impl ChangeIn {
    pub fn touches(&self) -> Touches {
        match self {
            Self::Describe { .. }
            | Self::SetRoles { .. }
            | Self::SetType { .. }
            | Self::SetNegatives { .. }
            | Self::SetKey { .. } => Touches::Mapping,
            Self::SetDashboard { .. } => Touches::Dashboard,
            Self::AddRule { .. }
            | Self::RemoveRule { .. }
            | Self::SetSeverity { .. }
            | Self::AddCell { .. }
            | Self::RemoveCell { .. } => Touches::Rules,
            Self::AddField { .. } | Self::RemoveField { .. } => Touches::Both,
        }
    }
}

/// Why a change cannot be made into the writer's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unknown(pub String);

fn named<T: DeserializeOwned>(name: &str) -> Result<T, Unknown> {
    serde_json::from_value(serde_json::Value::String(name.to_string()))
        .map_err(|_| Unknown(name.to_string()))
}

fn silver(name: &str) -> Result<SilverType, Unknown> {
    [
        SilverType::Text,
        SilverType::Number,
        SilverType::Date,
        SilverType::Boolean,
    ]
    .into_iter()
    .find(|s| s.name() == name)
    .ok_or_else(|| Unknown(name.to_string()))
}

/// What the server knows to translate: per field and per unmapped column,
/// its own proposal.
#[derive(Debug)]
pub struct Known<'a> {
    pub catalog: &'a Catalog,
    /// The mapped fields' proposals, by field.
    pub fields: &'a BTreeMap<String, ColumnProposal>,
    /// The unmapped columns' facts, by column.
    pub columns: &'a BTreeMap<String, ColumnFacts>,
    /// The table's update date for timeliness, if written.
    pub timeliness_date: Option<&'a str>,
}

/// The cell of `dimension` for `p`: proposed, else addable (validity of
/// `kind` when given).
fn cell_for(
    known: &Known<'_>,
    p: &ColumnProposal,
    dimension: &str,
    kind: Option<&str>,
) -> Result<MeasureCell, Unknown> {
    let d: Dimension = named(dimension)?;
    let kind: Option<ValidityKind> = kind.map(named).transpose()?;
    let proposed = p.measures.iter().find(|m| {
        m.dimension == d
            && (kind.is_none()
                || matches!(m.spec, MeasureSpec::Validity { kind: k, .. } if Some(k) == kind))
    });
    if let Some(c) = proposed {
        return Ok(c.clone());
    }
    let all = quality_proposal::addable(p, known.catalog, known.timeliness_date);
    quality_proposal::find_addable(&all, d, kind)
        .and_then(|a| a.cell.clone())
        .ok_or_else(|| Unknown(dimension.to_string()))
}

/// The validation `id` of `p`: proposed, else brought by an addable cell.
fn validation_for(known: &Known<'_>, p: &ColumnProposal, id: &str) -> Result<Validation, Unknown> {
    if let Some(v) = p.validations.iter().find(|v| v.id == id) {
        return Ok(v.clone());
    }
    quality_proposal::addable(p, known.catalog, known.timeliness_date)
        .into_iter()
        .flat_map(|a| a.validations)
        .find(|v| v.id == id)
        .ok_or_else(|| Unknown(id.to_string()))
}

fn proposal_of<'a>(known: &'a Known<'_>, field: &str) -> Result<&'a ColumnProposal, Unknown> {
    known
        .fields
        .get(field)
        .ok_or_else(|| Unknown(field.to_string()))
}

/// The writer's changes for `change`.
pub fn translate(change: &ChangeIn, known: &Known<'_>) -> Result<Vec<Change>, Unknown> {
    Ok(match change {
        ChangeIn::AddField {
            column,
            description,
            roles,
            measures,
            validations,
            negatives,
            validity_kind,
        } => {
            return added(
                known,
                column,
                description.as_deref(),
                (roles, measures, validations),
                (*negatives, validity_kind.as_deref()),
            )
        }
        ChangeIn::Describe { field, text } => vec![Change::Describe {
            field: field.clone(),
            text: text.clone().filter(|t| !t.trim().is_empty()),
        }],
        ChangeIn::SetRoles { field, roles } => vec![Change::SetRoles {
            field: field.clone(),
            roles: roles.clone(),
        }],
        ChangeIn::SetType { field, silver: s } => {
            let silver = silver(s)?;
            let semantic = proposal_of(known, field)
                .ok()
                .filter(|p| p.silver == silver)
                .and_then(|p| p.semantic);
            vec![Change::SetType {
                field: field.clone(),
                silver,
                semantic,
            }]
        }
        ChangeIn::SetNegatives { field, on } => vec![Change::SetNegatives {
            field: field.clone(),
            on: *on,
        }],
        ChangeIn::RemoveField { field } => vec![Change::RemoveField {
            field: field.clone(),
        }],
        ChangeIn::SetKey { fields } => vec![Change::SetKey(fields.clone())],
        ChangeIn::SetDashboard { shown } => vec![Change::SetDashboard(*shown)],
        ChangeIn::AddRule { field, id } => {
            let p = proposal_of(known, field)?;
            vec![Change::AddRule {
                field: field.clone(),
                validation: validation_for(known, p, id)?,
            }]
        }
        ChangeIn::RemoveRule { file, id } => vec![Change::RemoveRule {
            file: file.clone(),
            id: id.clone(),
        }],
        ChangeIn::SetSeverity { file, id, severity } => vec![Change::SetSeverity {
            file: file.clone(),
            id: id.clone(),
            severity: named::<Severity>(severity)?,
        }],
        ChangeIn::AddCell {
            field,
            dimension,
            kind,
        } => {
            let p = proposal_of(known, field)?;
            vec![Change::AddCell {
                field: field.clone(),
                cell: cell_for(known, p, dimension, kind.as_deref())?,
            }]
        }
        ChangeIn::RemoveCell { field, dimension } => vec![Change::RemoveCell {
            field: field.clone(),
            dimension: named(dimension)?,
        }],
    })
}

/// An unmapped column added with the kept roles, cells and validations of
/// its proposal, and any cell the person added from the catalog.
fn added(
    known: &Known<'_>,
    column: &str,
    description: Option<&str>,
    (roles, measures, validations): (&[String], &[String], &[String]),
    (negatives, kind): (bool, Option<&str>),
) -> Result<Vec<Change>, Unknown> {
    let facts = known
        .columns
        .get(column)
        .ok_or_else(|| Unknown(column.to_string()))?;
    let field = quality_columns::field_name(column);
    let p = super::read::proposed_for(facts.clone(), &field, (false, negatives), known.catalog)
        .ok_or_else(|| Unknown(column.to_string()))?;
    let mut out = vec![Change::AddField(NewField {
        field: field.clone(),
        column: column.to_string(),
        silver: p.silver,
        semantic: p.semantic,
        description: description
            .map(str::trim)
            .filter(|d| !d.is_empty())
            .map(str::to_owned),
        roles: roles.to_vec(),
        expires: p.expires,
        negatives,
    })];
    for d in measures {
        let validity = named::<Dimension>(d)? == Dimension::Validity;
        out.push(Change::AddCell {
            field: field.clone(),
            cell: cell_for(known, &p, d, kind.filter(|_| validity))?,
        });
    }
    for id in validations {
        out.push(Change::AddRule {
            field: field.clone(),
            validation: validation_for(known, &p, id)?,
        });
    }
    Ok(out)
}

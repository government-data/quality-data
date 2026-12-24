//! What the person chose in the form for a new table (decision 0111,
//! point 3), and the proposal it leaves: the server proposes again from
//! its own catalog with the key and negatives chosen, then keeps only what
//! was accepted. The browser sends names (columns, roles, dimensions,
//! validation ids, severities), never YAML.

use std::collections::{BTreeMap, BTreeSet};

use quality_columns::Role;
use quality_dimensions::Catalog;
use quality_proposal::{Options, TableProposal};
use quality_rules::model::{Dimension, Severity, ValidityKind};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use utoipa::ToSchema;

/// One column's choices. A column the body leaves out is not mapped.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ColumnChoice {
    pub column: String,
    pub description: Option<String>,
    /// The roles kept checked, by name.
    #[serde(default)]
    pub roles: Vec<String>,
    /// The dimensions whose cell it keeps: the proposed ones kept and any
    /// the column offers as addable (accuracy and timeliness as the table
    /// proposed them, per column).
    #[serde(default)]
    pub measures: Vec<String>,
    /// Validity's kind, when validity is added and the column offers several.
    #[serde(default)]
    pub validity_kind: Option<String>,
    /// The validations kept, by id.
    #[serde(default)]
    pub validations: Vec<String>,
    /// A kept validation's severity, when changed.
    #[serde(default)]
    pub severities: BTreeMap<String, String>,
}

/// `POST /quality/maps/{job}/publish`'s body.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Choices {
    /// Register the dataset's own dashboard (default on).
    #[serde(default = "on")]
    pub dashboard: bool,
    /// The key's columns.
    #[serde(default)]
    pub key: Vec<String>,
    /// The amount columns that allow negatives.
    #[serde(default)]
    pub negatives: Vec<String>,
    pub columns: Vec<ColumnChoice>,
    /// Keep accuracy's pairs and timeliness as proposed.
    #[serde(default = "on")]
    pub accuracy: bool,
    #[serde(default = "on")]
    pub timeliness: bool,
    /// The field linked to the owners' dashboard, if any.
    pub owners_field: Option<String>,
    /// The bucket the dataset's layers live in (decision 0114, layers per
    /// bucket): a data bucket marked for layers, or `qd-lake` / absent for
    /// the platform's. Never changed after.
    #[serde(default)]
    pub bucket: Option<String>,
    /// How each cut loads it (decision 0109): `snapshot` (default),
    /// `replace`, `incremental` (a files source's: every new file whole, no
    /// window) or `upsert`; set here so the first cut loads as chosen.
    #[serde(default)]
    pub load: Option<String>,
}

fn on() -> bool {
    true
}

/// Why the choices do not hold, as the API names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChoiceError {
    /// A column the table does not have.
    NoColumn(String),
    /// A name that is no role, dimension or severity.
    Unknown(String),
    /// A validation not offered for that column.
    NoValidation(String),
    /// Nothing mapped.
    Empty,
}

impl ChoiceError {
    /// Its reason on the wire.
    pub fn reason(&self) -> &'static str {
        match self {
            Self::NoColumn(_) => "no_column",
            Self::Unknown(_) => "unknown_name",
            Self::NoValidation(_) => "no_validation",
            Self::Empty => "no_column_mapped",
        }
    }

    /// The name it is about.
    pub fn name(&self) -> Option<&str> {
        match self {
            Self::NoColumn(n) | Self::Unknown(n) | Self::NoValidation(n) => Some(n),
            Self::Empty => None,
        }
    }
}

/// A snake_case name read as one of the rule language's enums.
fn named<T: DeserializeOwned>(name: &str) -> Result<T, ChoiceError> {
    serde_json::from_value(serde_json::Value::String(name.to_string()))
        .map_err(|_| ChoiceError::Unknown(name.to_string()))
}

fn role(name: &str) -> Result<Role, ChoiceError> {
    Role::ALL
        .into_iter()
        .find(|r| r.name() == name)
        .ok_or_else(|| ChoiceError::Unknown(name.to_string()))
}

/// The options the proposal is made again with.
pub fn options(c: &Choices) -> Options {
    Options {
        key: Some(c.key.clone()),
        negatives: c.negatives.iter().cloned().collect(),
        owners: None,
    }
}

/// `proposed` (made with [`options`]) reduced to what `c` accepts.
pub fn accepted(
    mut proposed: TableProposal,
    c: &Choices,
    catalog: &Catalog,
) -> Result<TableProposal, ChoiceError> {
    let by_column: BTreeMap<&str, &ColumnChoice> =
        c.columns.iter().map(|x| (x.column.as_str(), x)).collect();
    if let Some(missing) = by_column
        .keys()
        .find(|k| !proposed.columns.iter().any(|p| p.column == **k))
    {
        return Err(ChoiceError::NoColumn((*missing).to_string()));
    }
    proposed
        .columns
        .retain(|p| by_column.contains_key(p.column.as_str()));
    if proposed.columns.is_empty() {
        return Err(ChoiceError::Empty);
    }
    let date = proposed.timeliness.as_ref().map(|t| t.date.clone());
    let mut chosen: BTreeMap<String, Vec<Dimension>> = BTreeMap::new();
    for p in &mut proposed.columns {
        let choice = by_column[p.column.as_str()];
        let dims = column(p, choice, date.as_deref(), catalog)?;
        chosen.insert(p.field.clone(), dims);
    }
    let has = |f: &str, d: Dimension| chosen.get(f).is_some_and(|x| x.contains(&d));
    let kept: BTreeSet<String> = proposed.columns.iter().map(|p| p.field.clone()).collect();
    proposed.key.retain(|f| kept.contains(f));
    if c.accuracy {
        proposed.accuracy.retain(|a| {
            has(&a.income, Dimension::Accuracy) && has(&a.expenses, Dimension::Accuracy)
        });
    } else {
        proposed.accuracy.clear();
    }
    proposed.timeliness = proposed
        .timeliness
        .filter(|t| c.timeliness && kept.contains(&t.date));
    if let Some(t) = &mut proposed.timeliness {
        // Every kept field the person left (or put) under timeliness.
        t.fields = proposed
            .columns
            .iter()
            .filter(|p| p.field != t.date && has(&p.field, Dimension::Timeliness))
            .map(|p| p.field.clone())
            .collect();
    }
    Ok(proposed)
}

/// One column's choices applied to its proposal: roles, cells (proposed
/// kept, others added from the catalog), validations and severities.
/// Answers the dimensions chosen.
fn column(
    p: &mut quality_proposal::ColumnProposal,
    choice: &ColumnChoice,
    date: Option<&str>,
    catalog: &Catalog,
) -> Result<Vec<Dimension>, ChoiceError> {
    let roles: BTreeSet<Role> = choice
        .roles
        .iter()
        .map(|r| role(r))
        .collect::<Result<_, _>>()?;
    for r in &mut p.roles {
        r.checked = roles.contains(&r.role);
    }
    let extra: Vec<Role> = roles
        .iter()
        .copied()
        .filter(|r| !p.roles.iter().any(|o| o.role == *r))
        .collect();
    p.roles.extend(
        extra
            .into_iter()
            .map(|role| quality_proposal::RoleProposal {
                role,
                checked: true,
            }),
    );
    let dims: Vec<Dimension> = choice
        .measures
        .iter()
        .map(|d| named(d))
        .collect::<Result<_, _>>()?;
    let kind: Option<ValidityKind> = choice.validity_kind.as_deref().map(named).transpose()?;
    let addable = quality_proposal::addable(p, catalog, date);
    p.measures.retain(|m| dims.contains(&m.dimension));
    // Accuracy and timeliness are the table's (pairs, the date's list).
    let table = [Dimension::Accuracy, Dimension::Timeliness];
    for d in &dims {
        if table.contains(d) || p.measures.iter().any(|m| m.dimension == *d) {
            continue;
        }
        let a = quality_proposal::find_addable(&addable, *d, kind)
            .ok_or_else(|| ChoiceError::Unknown(d.name().to_string()))?;
        p.measures.extend(a.cell.clone());
    }
    let mut offered = p.validations.clone();
    for v in addable.iter().flat_map(|a| &a.validations) {
        if !offered.iter().any(|x| x.id == v.id) {
            offered.push(v.clone());
        }
    }
    if let Some(id) = choice
        .validations
        .iter()
        .find(|id| !offered.iter().any(|v| &v.id == *id))
    {
        return Err(ChoiceError::NoValidation(id.clone()));
    }
    offered.retain(|v| choice.validations.contains(&v.id));
    p.validations = offered;
    for v in &mut p.validations {
        if let Some(s) = choice.severities.get(&v.id) {
            v.spec.severity = named::<Severity>(s)?;
        }
    }
    Ok(dims)
}

//! The map form's writer (decision 0111, layer d).
//!
//! A dataset's files ([`DatasetFiles`]: its mapping and its rules files by
//! name) and a list of [`Change`]s in; the files after them out. A new
//! dataset is the same thing from a start ([`new_dataset`]): the accepted
//! proposal is turned into changes ([`changes_for`]) and applied to an
//! empty mapping and the global rules' skeleton. Every edit is a text
//! edit that keeps the rest of each file as written; this crate is the
//! only one that knows the files' layout:
//!
//! - the mapping (`catalog/datasets/<d>.yaml`): [`mapping_edit`];
//! - the global rules' `measures:` (`reglas_globales.yaml`): [`measures_edit`];
//! - one rules file per field (`<Field>.yaml`), rules `MAP-<Field>-<check>`:
//!   [`rules_edit`], rendered by [`render`].
//!
//! It checks what it wrote reads as rules (`quality-rules-model`); the
//! mapping's own checks and the lint are the service's.

mod flow;
mod mapping_edit;
mod measures_edit;
pub mod render;
pub mod rules_edit;
mod skeleton;
mod text;

use std::collections::BTreeMap;

use quality_columns::{Semantic, SilverType};
use quality_dimensions::MeasureSpec;
use quality_proposal::{AccuracyPair, MeasureCell, TableProposal, TimelinessProposal, Validation};
use quality_rules_model::{Dimension, Severity, GLOBAL_FILE};

pub use mapping_edit::MappingEditError;
pub use render::{written_dimension, PatternTexts, RuleContext, RuleDimension, RULE_DIMENSION};
pub use skeleton::{global_skeleton, mapping_start};

/// A dataset's files: its mapping and its rules files by name.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DatasetFiles {
    pub mapping: String,
    pub rules: BTreeMap<String, String>,
}

/// A field as it is added.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewField {
    pub field: String,
    pub column: String,
    pub silver: SilverType,
    pub semantic: Option<Semantic>,
    pub description: Option<String>,
    /// Role names, in order.
    pub roles: Vec<String>,
    pub expires: bool,
    pub negatives: bool,
}

/// One change to a dataset's files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    AddField(NewField),
    Describe {
        field: String,
        text: Option<String>,
    },
    /// The field's roles after the change: kept ones stay where they are
    /// written, new ones go last (as `key_fields.py` orders them).
    SetRoles {
        field: String,
        roles: Vec<String>,
    },
    SetType {
        field: String,
        silver: SilverType,
        semantic: Option<Semantic>,
    },
    SetNegatives {
        field: String,
        on: bool,
    },
    /// The field out of the mapping, its own rules file and every measure
    /// cell naming it.
    RemoveField {
        field: String,
    },
    SetKey(Vec<String>),
    /// `true` removes the line (absent = shown).
    SetDashboard(bool),
    /// The bucket the dataset's layers live in (decision 0114, layers per
    /// bucket); `None` removes the line (absent = `qd-lake`). Written when
    /// the dataset is first mapped only.
    SetBucket(Option<String>),
    /// A proposed validation into the field's own file.
    AddRule {
        field: String,
        validation: Validation,
    },
    RemoveRule {
        file: String,
        id: String,
    },
    SetSeverity {
        file: String,
        id: String,
        severity: Severity,
    },
    AddCell {
        field: String,
        cell: MeasureCell,
    },
    RemoveCell {
        field: String,
        dimension: Dimension,
    },
    AddPair(AccuracyPair),
    /// Timeliness's date and default days, and its fields added.
    SetTimeliness(TimelinessProposal),
}

/// Why the changes could not be written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriteError {
    Mapping(MappingEditError),
    /// A rule the change names is not in that file.
    NoRule {
        file: String,
        id: String,
    },
    /// What was written does not read as rules: the file and why.
    Rules {
        file: String,
        message: String,
    },
}

impl std::fmt::Display for WriteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Mapping(e) => write!(f, "mapping: {e:?}"),
            Self::NoRule { file, id } => write!(f, "{file}: no rule {id}"),
            Self::Rules { file, message } => write!(f, "{file}: {message}"),
        }
    }
}

impl std::error::Error for WriteError {}

impl From<MappingEditError> for WriteError {
    fn from(e: MappingEditError) -> Self {
        Self::Mapping(e)
    }
}

/// A field's own rules file.
pub fn field_file(field: &str) -> String {
    format!("{field}.yaml")
}

/// Where a new dataset reads from.
#[derive(Debug, Clone, Copy)]
pub struct Start<'a> {
    pub dataset: &'a str,
    /// Its bronze table's name.
    pub bronze: &'a str,
    pub source: &'a str,
    pub table: &'a str,
}

/// A new dataset's files: the accepted proposal's changes applied to a
/// mapping that reads `start` and the global rules' skeleton.
pub fn new_dataset(
    start: Start<'_>,
    accepted: &TableProposal,
    ctx: RuleContext<'_>,
) -> Result<DatasetFiles, WriteError> {
    let files = DatasetFiles {
        mapping: mapping_start(start.dataset, start.bronze, start.source, start.table),
        rules: BTreeMap::from([(GLOBAL_FILE.to_string(), global_skeleton(start.dataset))]),
    };
    apply(start.dataset, &files, &changes_for(accepted), ctx)
}

/// The changes that write an accepted proposal: every column's field,
/// roles checked, measure cells and validations; the key; accuracy and
/// timeliness.
pub fn changes_for(p: &TableProposal) -> Vec<Change> {
    let mut out = Vec::new();
    for c in &p.columns {
        out.push(Change::AddField(NewField {
            field: c.field.clone(),
            column: c.column.clone(),
            silver: c.silver,
            semantic: c.semantic,
            description: None,
            roles: c
                .roles
                .iter()
                .filter(|r| r.checked)
                .map(|r| r.role.name().to_string())
                .collect(),
            expires: c.expires,
            negatives: c.negatives,
        }));
        out.extend(c.measures.iter().map(|cell| Change::AddCell {
            field: c.field.clone(),
            cell: cell.clone(),
        }));
        out.extend(c.validations.iter().map(|v| Change::AddRule {
            field: c.field.clone(),
            validation: v.clone(),
        }));
    }
    if !p.key.is_empty() {
        out.push(Change::SetKey(p.key.clone()));
    }
    out.extend(p.accuracy.iter().cloned().map(Change::AddPair));
    if let Some(t) = &p.timeliness {
        out.push(Change::SetTimeliness(t.clone()));
    }
    out
}

/// `files` after `changes`, each rules file it wrote checked.
pub fn apply(
    dataset: &str,
    files: &DatasetFiles,
    changes: &[Change],
    ctx: RuleContext<'_>,
) -> Result<DatasetFiles, WriteError> {
    let mut out = files.clone();
    let mut mapping = mapping_edit::MappingText::new(&files.mapping);
    for change in changes {
        mapping_change(&mut mapping, change)?;
        rules_change(dataset, &mut out.rules, change, ctx)?;
    }
    out.mapping = mapping.text();
    for (file, text) in &out.rules {
        if files.rules.get(file) != Some(text) {
            quality_rules_model::parse(text).map_err(|e| WriteError::Rules {
                file: file.clone(),
                message: e.to_string(),
            })?;
        }
    }
    Ok(out)
}

fn mapping_change(m: &mut mapping_edit::MappingText, change: &Change) -> Result<(), WriteError> {
    let q = text::quoted;
    match change {
        Change::AddField(f) => m.add_field(&f.field, &field_pairs(f))?,
        Change::Describe { field, text } => {
            m.set_field_value(field, "description", text.as_deref().map(q).as_deref())?
        }
        Change::SetRoles { field, roles } => {
            let current = m
                .field_value(field, "roles")
                .and_then(|v| text::flow_items(&v))
                .unwrap_or_default();
            let ordered = ordered_roles(&current, roles);
            let value = (!ordered.is_empty()).then(|| format!("[{}]", ordered.join(", ")));
            m.set_field_value(field, "roles", value.as_deref())?;
        }
        Change::SetType {
            field,
            silver,
            semantic,
        } => {
            m.set_field_value(field, "type", Some(silver.name()))?;
            m.set_field_value(field, "semantic", semantic.map(Semantic::name))?;
        }
        Change::SetNegatives { field, on } => {
            m.set_field_value(field, "negatives", on.then_some("true"))?
        }
        Change::RemoveField { field } => m.remove_field(field)?,
        Change::SetKey(fields) => {
            let value = (!fields.is_empty()).then(|| format!("[{}]", fields.join(", ")));
            m.set_top("key", value.as_deref())?;
        }
        Change::SetDashboard(shown) => m.set_top("dashboard", (!shown).then_some("false"))?,
        Change::SetBucket(bucket) => {
            let quoted = bucket.as_deref().map(text::quoted);
            m.set_top("bucket", quoted.as_deref())?;
        }
        _ => {}
    }
    Ok(())
}

/// Roles kept where they are written, new ones last.
fn ordered_roles(current: &[String], wanted: &[String]) -> Vec<String> {
    current
        .iter()
        .filter(|r| wanted.contains(r))
        .chain(wanted.iter().filter(|r| !current.contains(r)))
        .cloned()
        .collect()
}

fn field_pairs(f: &NewField) -> Vec<(String, String)> {
    let mut pairs = vec![
        ("column".to_string(), text::quoted(&f.column)),
        ("type".to_string(), f.silver.name().to_string()),
    ];
    if let Some(s) = f.semantic {
        pairs.push(("semantic".into(), s.name().into()));
    }
    if let Some(d) = &f.description {
        pairs.push(("description".into(), text::quoted(d)));
    }
    if !f.roles.is_empty() {
        pairs.push(("roles".into(), format!("[{}]", f.roles.join(", "))));
    }
    if f.expires {
        pairs.push(("expires".into(), "true".into()));
    }
    if f.negatives {
        pairs.push(("negatives".into(), "true".into()));
    }
    pairs
}

fn rules_change(
    dataset: &str,
    rules: &mut BTreeMap<String, String>,
    change: &Change,
    ctx: RuleContext<'_>,
) -> Result<(), WriteError> {
    let global = |rules: &mut BTreeMap<String, String>| {
        let text = rules
            .get(GLOBAL_FILE)
            .cloned()
            .unwrap_or_else(|| global_skeleton(dataset));
        measures_edit::MeasuresText::new(&text)
    };
    match change {
        Change::AddRule { field, validation } => {
            let file = field_file(field);
            let indent = rules.get(&file).map_or(2, |t| rules_edit::dash_indent(t));
            let item = render::rule_item(field, validation, ctx, indent);
            let text =
                rules_edit::with_items(rules.get(&file).map(String::as_str), dataset, &[item]);
            rules.insert(file, text);
        }
        Change::RemoveRule { file, id } => {
            let text = rules
                .get(file)
                .and_then(|t| rules_edit::without_rule(t, id))
                .ok_or_else(|| WriteError::NoRule {
                    file: file.clone(),
                    id: id.clone(),
                })?;
            // A field's file left with no rule and nothing else goes.
            if quality_rules_model::holds_nothing(file, &text) {
                rules.remove(file);
            } else {
                rules.insert(file.clone(), text);
            }
        }
        Change::SetSeverity { file, id, severity } => {
            let text = rules
                .get(file)
                .and_then(|t| rules_edit::with_severity(t, id, severity.name()))
                .ok_or_else(|| WriteError::NoRule {
                    file: file.clone(),
                    id: id.clone(),
                })?;
            rules.insert(file.clone(), text);
        }
        Change::AddCell { field, cell } => {
            let mut m = global(rules);
            cell_edit(&mut m, field, cell.dimension, Some(&cell.spec));
            put_global(rules, &m);
        }
        Change::RemoveCell { field, dimension } => {
            let mut m = global(rules);
            match dimension {
                // A pair goes whole: its other field measures nothing alone.
                Dimension::Accuracy => m.drop_pairs_of(field),
                Dimension::Consistency => m.mapped("consistency", field, None),
                _ => cell_edit(&mut m, field, *dimension, None),
            }
            put_global(rules, &m);
        }
        Change::AddPair(p) => {
            let mut m = global(rules);
            m.add_pair(&p.income, &p.expenses);
            put_global(rules, &m);
        }
        Change::SetTimeliness(t) => {
            let mut m = global(rules);
            for f in &t.fields {
                m.listed(&["timeliness", "fields"], f, true);
            }
            m.timeliness_value("date", &t.date);
            m.timeliness_value("default_days", &t.default_days.to_string());
            put_global(rules, &m);
        }
        Change::RemoveField { field } => {
            rules.remove(&field_file(field));
            let mut m = global(rules);
            for d in quality_dimensions::DIMENSIONS {
                cell_edit(&mut m, field, d, None);
            }
            m.mapped("consistency", field, None);
            m.drop_pairs_of(field);
            put_global(rules, &m);
        }
        _ => {}
    }
    Ok(())
}

/// A field's cell in `dimension` written (`Some`) or removed. Accuracy is
/// by pair ([`Change::AddPair`]); consistency is never proposed.
fn cell_edit(
    m: &mut measures_edit::MeasuresText,
    field: &str,
    dimension: Dimension,
    spec: Option<&MeasureSpec>,
) {
    let on = spec.is_some();
    match dimension {
        Dimension::Completeness => m.listed(&["completeness"], field, on),
        Dimension::Timeliness => m.listed(&["timeliness", "fields"], field, on),
        Dimension::Uniqueness => m.mapped("uniqueness", field, on.then_some("{}")),
        Dimension::Validity => {
            let value = spec.map(validity_value);
            m.mapped("validity", field, value.as_deref());
        }
        Dimension::Accuracy | Dimension::Consistency => {}
    }
}

/// A validity cell as `sfc_matrix.py` writes it: the kind, or a date's
/// range `{ date: { min, max } }`.
fn validity_value(spec: &MeasureSpec) -> String {
    match spec {
        MeasureSpec::Validity { kind, min, max } if min.is_some() || max.is_some() => {
            let q = text::quoted;
            let mut bounds = Vec::new();
            if let Some(m) = min {
                bounds.push(format!("min: {}", q(m)));
            }
            if let Some(m) = max {
                bounds.push(format!("max: {}", q(m)));
            }
            format!("{{ {}: {{ {} }} }}", kind.name(), bounds.join(", "))
        }
        MeasureSpec::Validity { kind, .. } => kind.name().to_string(),
        MeasureSpec::Listed => "{}".to_string(),
    }
}

fn put_global(rules: &mut BTreeMap<String, String>, m: &measures_edit::MeasuresText) {
    rules.insert(GLOBAL_FILE.to_string(), m.text());
}

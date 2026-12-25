//! The form's words on the wire (decision 0111): what the API answers,
//! built from the engine's domain values ([`TableProposal`]) and the
//! catalog's texts. Plain names and strings: the browser never sees a
//! domain type, and the domain never sees these.

use quality_dimensions::{Catalog, CheckSpec, FormatSpec, Language, MeasureSpec};
use quality_map_writer::{PatternTexts, RuleContext};
use quality_proposal::{Addable, ColumnProposal, TableProposal, Validation};
use serde::Serialize;
use utoipa::ToSchema;

/// A role offered for a field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct RoleOut {
    pub role: String,
    /// Proposed checked; unchecked: offered only.
    pub checked: bool,
}

/// A field's cell in a dimension's measure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct CellOut {
    pub dimension: String,
    /// Validity's kind (`document`, `email`…), when it is validity.
    pub kind: Option<String>,
}

/// A dimension the person may add to a column beyond the proposal, with
/// the cell and validations it brings; or why it cannot be added there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct AddableOut {
    pub dimension: String,
    /// Validity's kind (`document`, `date`…): one option per kind.
    pub kind: Option<String>,
    pub validations: Vec<ValidationOut>,
    /// Not addable to one field: `pair` (accuracy), `expression`
    /// (consistency), `no_date` (timeliness without an update date),
    /// `no_kind` (validity, no kind fits the type).
    pub unavailable: Option<String>,
}

/// A basic validation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ValidationOut {
    /// `MAP-<Field>-<check>`.
    pub id: String,
    pub dimension: String,
    /// The rule's pattern (`required`, `format`, `range`, `unique`).
    pub check: String,
    /// What it checks, in the request's language ("Formato de documento").
    pub label: String,
    /// The alert the rule carries.
    pub alert: String,
    pub severity: String,
    /// Its parameters as the rule writes them (`named: email`, `min: 0`).
    pub detail: Option<String>,
    /// The rule as the map writes it, formatted (decision 0117).
    pub code: String,
}

/// One column as the form shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ColumnOut {
    pub column: String,
    pub field: String,
    /// The class the engine read (`document`, `amount`, `owner_code`…).
    pub class: String,
    /// `text`, `number`, `date`, `boolean`.
    pub silver: String,
    pub semantic: Option<String>,
    pub expires: bool,
    pub key_candidate: bool,
    pub in_key: bool,
    /// An amount: the form offers "Admite negativos".
    pub negatives_option: bool,
    pub negatives: bool,
    pub roles: Vec<RoleOut>,
    pub measures: Vec<CellOut>,
    pub validations: Vec<ValidationOut>,
    /// Every dimension that may be added, from the catalog.
    pub addable: Vec<AddableOut>,
}

/// Accuracy's pair.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct PairOut {
    pub income: String,
    pub expenses: String,
}

/// Timeliness as proposed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct TimelinessOut {
    pub date: String,
    pub fields: Vec<String>,
    pub default_days: u32,
    /// A record with no days of its own is late once its update date is
    /// older than this: `default_days` plus the rule's grace.
    pub late_after_days: u32,
}

/// The owners' dashboard control (decision 0112): offered only when the
/// installation has an owners' directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ProposedOwnersOut {
    /// The directory's dataset.
    pub directory: String,
    /// The field proposed, when one matched the directory's key.
    pub proposed: Option<String>,
    /// The fields that may be linked (codes, as text).
    pub candidates: Vec<String>,
}

/// The whole proposal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ProposalOut {
    pub columns: Vec<ColumnOut>,
    /// The key's fields.
    pub key: Vec<String>,
    pub accuracy: Vec<PairOut>,
    pub timeliness: Option<TimelinessOut>,
    pub owners: Option<ProposedOwnersOut>,
    /// "Quality · <Tabla>": the dashboard the switch registers.
    pub dashboard_title: String,
    /// Where the dataset's layers may go (decision 0114, layers per
    /// bucket): `qd-lake` first, then each data bucket marked for layers.
    pub buckets: Vec<String>,
    /// The one bucket it may go to, when it is set already: its files
    /// source's data bucket, or where a dataset of that name lives.
    pub bucket_only: Option<String>,
    /// A files source's table (decision 0114, amendment of 2026-12-24):
    /// the form offers how its files load (whole, replacing, or each new
    /// file added).
    pub files: bool,
}

/// The dashboard's title for a table (`DemoDB.dbo.ClientesDemo` →
/// "Quality · ClientesDemo"); Superset's dashboards ship in Spanish only,
/// so it is the same in both locales.
pub fn dashboard_title(table: &str) -> String {
    let last = table.rsplit('.').next().unwrap_or(table);
    format!("Quality · {last}")
}

fn detail(v: &Validation) -> Option<String> {
    match &v.spec.check {
        CheckSpec::Format(FormatSpec::Named(n)) => Some(format!("named: {}", n.name())),
        CheckSpec::Format(FormatSpec::Pattern(p)) => Some(format!("pattern: {}", p.name())),
        CheckSpec::Range { min, max } => {
            let bound = |k: &str, b: &Option<String>| b.as_ref().map(|b| format!("{k}: {b}"));
            let parts: Vec<String> = [bound("min", min), bound("max", max)]
                .into_iter()
                .flatten()
                .collect();
            Some(parts.join(", "))
        }
        CheckSpec::Required | CheckSpec::Unique => None,
    }
}

/// What showing a validation needs: the catalog, the language of the
/// screen and the installation's patterns (its code).
#[derive(Debug, Clone, Copy)]
pub struct Shown<'a> {
    pub catalog: &'a Catalog,
    pub language: Language,
    pub texts: &'a PatternTexts,
}

/// The rule `v` of `field` as the map writes it, formatted (decision 0117).
pub fn rule_code(field: &str, v: &Validation, catalog: &Catalog, texts: &PatternTexts) -> String {
    let ctx = RuleContext {
        catalog,
        language: crate::proposal::RULES_LANGUAGE,
        patterns: texts,
    };
    let item = quality_map_writer::render::rule_item(field, v, ctx, 2).join("\n");
    let file = crate::rules_format::formatted(&format!("rules:\n{item}\n"));
    quality_rules::lint::rules_code(&file)
        .into_iter()
        .next()
        .map(|r| r.code)
        .unwrap_or(item)
}

/// A validation of `field` as `shown`.
pub fn validation(field: &str, v: &Validation, shown: Shown<'_>) -> ValidationOut {
    let (catalog, language) = (shown.catalog, shown.language);
    let text = |name: &str| catalog.text(name, language).unwrap_or(name).to_string();
    ValidationOut {
        id: v.id.clone(),
        dimension: v.dimension.name().into(),
        check: v.spec.check.pattern().name().into(),
        label: text(&v.spec.label),
        alert: text(&v.spec.alert),
        severity: v.spec.severity.name().into(),
        detail: detail(v),
        code: rule_code(field, v, catalog, shown.texts),
    }
}

fn cell_out(dimension: quality_rules::model::Dimension, spec: &MeasureSpec) -> CellOut {
    CellOut {
        dimension: dimension.name().into(),
        kind: match spec {
            MeasureSpec::Validity { kind, .. } => Some(kind.name().into()),
            MeasureSpec::Listed => None,
        },
    }
}

/// The ways to add each dimension to `field`.
pub fn addable(field: &str, all: &[Addable], shown: Shown<'_>) -> Vec<AddableOut> {
    all.iter()
        .map(|a| AddableOut {
            dimension: a.dimension.name().into(),
            kind: a.kind().map(|k| k.name().into()),
            validations: a
                .validations
                .iter()
                .map(|v| validation(field, v, shown))
                .collect(),
            unavailable: a.unavailable.map(|u| u.name().into()),
        })
        .collect()
}

/// A column as `shown`; `date` is the table's update date field.
pub fn column(c: &ColumnProposal, shown: Shown<'_>, date: Option<&str>) -> ColumnOut {
    ColumnOut {
        column: c.column.clone(),
        field: c.field.clone(),
        class: c.class.name().into(),
        silver: c.silver.name().into(),
        semantic: c.semantic.map(|s| s.name().into()),
        expires: c.expires,
        key_candidate: c.key_candidate,
        in_key: c.in_key,
        negatives_option: c.class == quality_columns::ColumnClass::Amount,
        negatives: c.negatives,
        roles: c
            .roles
            .iter()
            .map(|r| RoleOut {
                role: r.role.name().into(),
                checked: r.checked,
            })
            .collect(),
        measures: c
            .measures
            .iter()
            .map(|m| cell_out(m.dimension, &m.spec))
            .collect(),
        validations: c
            .validations
            .iter()
            .map(|v| validation(&c.field, v, shown))
            .collect(),
        addable: addable(
            &c.field,
            &quality_proposal::addable(c, shown.catalog, date),
            shown,
        ),
    }
}

/// `c` with the table's cells of its field: accuracy when paired,
/// timeliness when listed (the form shows them per column).
fn with_table_cells(mut out: ColumnOut, p: &TableProposal) -> ColumnOut {
    use quality_rules::model::Dimension;
    let f = out.field.as_str();
    let mut extra = Vec::new();
    if p.accuracy.iter().any(|a| a.income == f || a.expenses == f) {
        extra.push(cell_out(Dimension::Accuracy, &MeasureSpec::Listed));
    }
    if p.timeliness
        .as_ref()
        .is_some_and(|t| t.fields.iter().any(|x| x == f))
    {
        extra.push(cell_out(Dimension::Timeliness, &MeasureSpec::Listed));
    }
    out.measures.extend(extra);
    out
}

/// The whole proposal in `language`; `owners` as the caller worked it out.
pub fn proposal(
    p: &TableProposal,
    table: &str,
    owners: Option<ProposedOwnersOut>,
    shown: Shown<'_>,
) -> ProposalOut {
    ProposalOut {
        buckets: vec![crate::layers_bucket::PLATFORM.to_string()],
        bucket_only: None,
        files: false,
        columns: p
            .columns
            .iter()
            .map(|c| {
                let date = p.timeliness.as_ref().map(|t| t.date.as_str());
                with_table_cells(column(c, shown, date), p)
            })
            .collect(),
        key: p.key.clone(),
        accuracy: p
            .accuracy
            .iter()
            .map(|a| PairOut {
                income: a.income.clone(),
                expenses: a.expenses.clone(),
            })
            .collect(),
        timeliness: p.timeliness.as_ref().map(|t| TimelinessOut {
            date: t.date.clone(),
            fields: t.fields.clone(),
            default_days: t.default_days,
            late_after_days: t.default_days + quality_rules::check::GRACE_DAYS,
        }),
        owners,
        dashboard_title: dashboard_title(table),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_title_is_the_tables_last_part() {
        assert_eq!(
            dashboard_title("DemoDB.dbo.ClientesDemo"),
            "Quality · ClientesDemo"
        );
        assert_eq!(dashboard_title("clientes"), "Quality · clientes");
    }
}

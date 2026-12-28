//! What the engine proposes. Domain values (the catalog's specs, the
//! columns' classes); the API turns them into its own DTOs.

use quality_columns::{ColumnClass, Role, Semantic, SilverType};
use quality_dimensions::{MeasureSpec, ValidationSpec};
use quality_rules_model::Dimension;

/// A role offered for a field: checked (proposed) or offered unchecked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoleProposal {
    pub role: Role,
    pub checked: bool,
}

/// A field's cell in a dimension's measure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeasureCell {
    pub dimension: Dimension,
    pub spec: MeasureSpec,
}

/// A basic validation for a field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Validation {
    /// `MAP-<Field>-<check>`.
    pub id: String,
    /// The catalog's dimension it was proposed under (its measure's).
    pub dimension: Dimension,
    pub spec: ValidationSpec,
}

/// One column's proposal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnProposal {
    pub column: String,
    pub field: String,
    pub class: ColumnClass,
    pub silver: SilverType,
    pub semantic: Option<Semantic>,
    pub expires: bool,
    pub secondary: bool,
    /// The engine would offer it as (part of) the key.
    pub key_candidate: bool,
    /// It is in the key the proposal follows (chosen, or the candidates).
    pub in_key: bool,
    /// It "Allows negatives" (an amount's option).
    pub negatives: bool,
    pub roles: Vec<RoleProposal>,
    pub measures: Vec<MeasureCell>,
    pub validations: Vec<Validation>,
}

/// A proposed validation's id: `MAP-<Field>-<check>`.
pub fn validation_id(field: &str, pattern: quality_rules_model::Pattern) -> String {
    format!("MAP-{field}-{}", pattern.name())
}

impl ColumnProposal {
    /// The proposal for a field named `field` (a mapped field whose name
    /// is not its column's): the field and its validations' ids renamed.
    #[must_use]
    pub fn renamed(mut self, field: &str) -> Self {
        for v in &mut self.validations {
            v.id = validation_id(field, v.spec.check.pattern());
        }
        self.field = field.to_string();
        self
    }

    /// Whether a role is proposed checked.
    pub fn has_role(&self, role: Role) -> bool {
        self.roles.iter().any(|r| r.role == role && r.checked)
    }
}

/// Accuracy's income and expenses pair, by field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccuracyPair {
    pub income: String,
    pub expenses: String,
}

/// Timeliness: the update date and the fields measured, by field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimelinessProposal {
    pub date: String,
    pub fields: Vec<String>,
    pub default_days: u32,
}

/// The owners' dashboard link (decision 0112): `owners_dashboard:
/// { reference, field }` in the table's global rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnersLink {
    pub reference: String,
    pub field: String,
}

/// A table's proposal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableProposal {
    pub columns: Vec<ColumnProposal>,
    /// The key's fields.
    pub key: Vec<String>,
    pub accuracy: Vec<AccuracyPair>,
    pub timeliness: Option<TimelinessProposal>,
    pub owners_dashboard: Option<OwnersLink>,
}

impl TableProposal {
    /// The column whose field is `field`.
    pub fn field(&self, field: &str) -> Option<&ColumnProposal> {
        self.columns.iter().find(|c| c.field == field)
    }

    /// The fields holding `role` checked, in column order.
    pub fn with_role(&self, role: Role) -> Vec<&str> {
        self.columns
            .iter()
            .filter(|c| c.has_role(role))
            .map(|c| c.field.as_str())
            .collect()
    }
}

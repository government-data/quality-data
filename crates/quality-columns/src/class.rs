//! The vocabulary of a classified column: its class, the silver and
//! semantic types a class maps to, and the field roles the form may
//! propose. One enum each, so no name is written twice: every place that
//! needs the text asks [`ColumnClass::name`] and the like.

use serde::{Deserialize, Serialize};

/// What a column is for the map form (decision 0111, point 2). The catalog
/// of dimensions is keyed by these names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColumnClass {
    /// A person's or company's identity document number (`Nit`, `Cedula`).
    Document,
    /// The kind of identity document (`TipIdnent`, `TipoDoc`).
    DocumentType,
    /// A person's or company's name, given names and surnames.
    Name,
    Email,
    /// A mobile or phone number.
    Mobile,
    BirthDate,
    /// The date of the record's last update.
    Updated,
    /// Any other date.
    Date,
    /// A money amount: income, expenses, assets, liabilities, a value.
    Amount,
    /// A code results are grouped by: office, branch, channel, zone, product.
    GroupingCode,
    /// The code of the record's owner (decision 0112): advisor, executive.
    OwnerCode,
    /// The segment: client type, person type.
    Segment,
    /// A yes/no or state value.
    Flag,
    /// Long free text.
    FreeText,
    /// None of the above.
    Other,
}

impl ColumnClass {
    /// Every class, in the order the form lists them.
    pub const ALL: [ColumnClass; 15] = [
        Self::Document,
        Self::DocumentType,
        Self::Name,
        Self::Email,
        Self::Mobile,
        Self::BirthDate,
        Self::Updated,
        Self::Date,
        Self::Amount,
        Self::GroupingCode,
        Self::OwnerCode,
        Self::Segment,
        Self::Flag,
        Self::FreeText,
        Self::Other,
    ];

    /// Its name as the catalog writes it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Document => "document",
            Self::DocumentType => "document_type",
            Self::Name => "name",
            Self::Email => "email",
            Self::Mobile => "mobile",
            Self::BirthDate => "birth_date",
            Self::Updated => "updated",
            Self::Date => "date",
            Self::Amount => "amount",
            Self::GroupingCode => "grouping_code",
            Self::OwnerCode => "owner_code",
            Self::Segment => "segment",
            Self::Flag => "flag",
            Self::FreeText => "free_text",
            Self::Other => "other",
        }
    }

    /// The class written `name`.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.name() == name)
    }
}

/// A field's silver type (the mapping's `type`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SilverType {
    Text,
    Number,
    Date,
    Boolean,
}

impl SilverType {
    /// Its name as the mapping writes it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Number => "number",
            Self::Date => "date",
            Self::Boolean => "boolean",
        }
    }
}

/// What a field's values mean (the mapping's `semantic`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Semantic {
    Document,
    Email,
    Mobile,
    Amount,
    Code,
    FreeText,
    Flag,
}

impl Semantic {
    /// Its name as the mapping writes it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Document => "document",
            Self::Email => "email",
            Self::Mobile => "mobile",
            Self::Amount => "amount",
            Self::Code => "code",
            Self::FreeText => "free_text",
            Self::Flag => "flag",
        }
    }
}

/// The field roles the form proposes (a subset of the mapping's roles;
/// `owner` is never one: the owners' link is the table's
/// `owners_dashboard`, decision 0112).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Entity,
    Dimension,
    Segment,
    Updated,
    OutlierAmount,
    Drift,
    Active,
    DocumentType,
    DocumentNumber,
    DisplayName,
}

impl Role {
    /// Every role the form proposes.
    pub const ALL: [Role; 10] = [
        Self::Entity,
        Self::Dimension,
        Self::Segment,
        Self::Updated,
        Self::OutlierAmount,
        Self::Drift,
        Self::Active,
        Self::DocumentType,
        Self::DocumentNumber,
        Self::DisplayName,
    ];

    /// Its name as the mapping writes it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Entity => "entity",
            Self::Dimension => "dimension",
            Self::Segment => "segment",
            Self::Updated => "updated",
            Self::OutlierAmount => "outlier_amount",
            Self::Drift => "drift",
            Self::Active => "active",
            Self::DocumentType => "document_type",
            Self::DocumentNumber => "document_number",
            Self::DisplayName => "display_name",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_class_reads_back_from_its_name() {
        for c in ColumnClass::ALL {
            assert_eq!(ColumnClass::from_name(c.name()), Some(c));
        }
        assert_eq!(ColumnClass::from_name("key"), None);
    }
}

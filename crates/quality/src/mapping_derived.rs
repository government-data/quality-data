//! A mapping's derived fields (decision 0114, amendment of 2026-12-27,
//! ruling 7): each a restricted expression over the row's mapped fields
//! ([`crate::derived_expr`]), typed, written to silver at derive time and
//! versioned with the mapping. A row whose inputs are all present but whose
//! expression gives no value (a division by zero, a text that is no
//! number) keeps the field empty and names it in silver's `_not_derived`,
//! counted on the cut: never a silent null.

use schemars::JsonSchema;
use serde::Deserialize;

use super::Kind;

/// A derived field.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Derived {
    /// The expression over the mapped fields (`Saldo * Tasa / 100`,
    /// `upper(trim(Nombre)) || ' ' || Apellido`).
    pub expr: String,
    /// Its type in silver.
    #[serde(rename = "type")]
    pub kind: Kind,
    /// What the field holds.
    pub description: Option<String>,
}

/// Silver's column naming the derived fields a row could not derive.
pub const NOT_DERIVED: &str = "_not_derived";

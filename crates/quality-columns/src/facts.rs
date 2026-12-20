//! What is known of a column before it is classified: its metadata and,
//! when a map job sampled the table, the sample's aggregates (never a
//! value, decision 0038).

use serde::{Deserialize, Serialize};

/// How many of a column's non-empty sampled values look like each kind,
/// by the installation's patterns (`QUALITY_SEMANTIC_PATTERNS`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Looks {
    pub email: u64,
    pub mobile: u64,
    pub document: u64,
    pub date: u64,
    pub number: u64,
    pub flag: u64,
}

/// A column's sample, aggregated.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sample {
    /// Rows in the sample.
    pub rows: u64,
    /// Sampled values that are empty (`NULL` or blank).
    pub empty: u64,
    pub distinct: u64,
    pub min_length: Option<u32>,
    pub max_length: Option<u32>,
    pub looks: Looks,
}

impl Sample {
    /// Sampled values that are not empty.
    pub fn filled(&self) -> u64 {
        self.rows.saturating_sub(self.empty)
    }

    /// Whether at least `share` of the filled values are `n`.
    pub fn mostly(&self, n: u64, share: f64) -> bool {
        let filled = self.filled();
        filled > 0 && n as f64 / filled as f64 >= share
    }
}

/// A column as the form knows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColumnFacts {
    /// As the source names it.
    pub name: String,
    /// As the engine reads it (`VARCHAR`, `INTEGER`, `DECIMAL(14,2)`…).
    pub declared_type: String,
    pub nullable: bool,
    /// Declared by the source (Trino never reports one; kept for others).
    pub primary_key: bool,
    /// `None` when nothing was sampled (a mapped dataset, Map the whole table).
    pub sample: Option<Sample>,
}

impl ColumnFacts {
    /// A column known by its name and declared type only.
    pub fn named(name: &str, declared_type: &str) -> Self {
        Self {
            name: name.to_string(),
            declared_type: declared_type.to_string(),
            nullable: true,
            primary_key: false,
            sample: None,
        }
    }

    /// The declared type, uppercase.
    fn declared(&self) -> String {
        self.declared_type.to_ascii_uppercase()
    }

    /// Whether the engine declares a number.
    pub fn numeric(&self) -> bool {
        let d = self.declared();
        [
            "INT", "DECIMAL", "NUMERIC", "DOUBLE", "FLOAT", "REAL", "NUMBER",
        ]
        .iter()
        .any(|t| d.contains(t))
    }

    /// Whether the engine declares a date or a timestamp.
    pub fn temporal(&self) -> bool {
        let d = self.declared();
        d.starts_with("DATE") || d.starts_with("TIMESTAMP")
    }

    /// Whether the engine declares a boolean.
    pub fn boolean(&self) -> bool {
        self.declared().contains("BOOL")
    }
}

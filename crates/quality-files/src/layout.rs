//! A part's layout (decision 0114, points 5 and 7): how its bytes are read
//! and what its columns are, each item marked detected (with a confidence)
//! or confirmed by a person. The saved layout is the part's listing: its
//! columns and Trino types are what the map form reads like any table's.

use serde::{Deserialize, Serialize};

use crate::encoding::Encoding;
use crate::types::ColumnType;

/// Where an item of a layout came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "origin")]
pub enum Origin {
    /// Guessed from the file; `confidence` in percent (0–100).
    Detected { confidence: u8 },
    /// Set or accepted by a person (`by`: the account; `at`: RFC 3339).
    Confirmed { by: String, at: String },
}

/// One item of a layout and where it came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item<T> {
    pub value: T,
    #[serde(flatten)]
    pub origin: Origin,
}

impl<T> Item<T> {
    /// A guess with its confidence.
    pub fn detected(value: T, confidence: u8) -> Self {
        Self {
            value,
            origin: Origin::Detected {
                confidence: confidence.min(100),
            },
        }
    }

    /// Whether a person confirmed it.
    pub fn confirmed(&self) -> bool {
        matches!(self.origin, Origin::Confirmed { .. })
    }

    /// The same value, confirmed by `by` at `at`.
    pub fn confirm(&mut self, by: &str, at: &str) {
        self.origin = Origin::Confirmed {
            by: by.to_owned(),
            at: at.to_owned(),
        };
    }
}

/// How records and fields are cut out of the bytes.
///
/// Extension point (Phase 2): `FixedWidth { starts, width }` (boundaries
/// a person drags; records are lines, fields cut by position), as
/// `Sheet` was added: a variant here, a branch in detection, checking and
/// field cutting; types, rejects, provenance and file selection stay as
/// they are.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "format")]
#[non_exhaustive]
pub enum Format {
    /// Delimited text: CSV, TSV, TXT with a separator.
    Delimited {
        /// `None`: one field per line.
        separator: Item<Option<char>>,
        /// The quote that may open a field (doubled inside to escape).
        quote: Item<Option<char>>,
    },
    /// A sheet of a workbook (Excel `.xlsx`/`.xls`, OpenDocument `.ods`):
    /// its name and the row its table starts at (1-based: its header's,
    /// or its first row of data). See [`crate::sheet`].
    Sheet {
        sheet: Item<String>,
        first_row: Item<u32>,
    },
}

/// One column: its name in the file (or `col_N`) and its type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Column {
    pub name: String,
    #[serde(rename = "type")]
    pub ty: Item<ColumnType>,
}

/// A part's layout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Layout {
    pub format: Format,
    pub encoding: Item<Encoding>,
    /// Whether the first record names the columns.
    pub header: Item<bool>,
    pub columns: Vec<Column>,
}

impl Layout {
    /// The separator and quote of a delimited layout (none for a sheet).
    pub fn delimiters(&self) -> (Option<char>, Option<char>) {
        match &self.format {
            Format::Delimited { separator, quote } => (separator.value, quote.value),
            Format::Sheet { .. } => (None, None),
        }
    }

    /// The sheet a workbook's layout reads, if it is one.
    pub fn sheet(&self) -> Option<&str> {
        match &self.format {
            Format::Sheet { sheet, .. } => Some(&sheet.value),
            Format::Delimited { .. } => None,
        }
    }

    /// The columns' names.
    pub fn names(&self) -> Vec<&str> {
        self.columns.iter().map(|c| c.name.as_str()).collect()
    }

    /// The part's listing: each column with its Trino type, as
    /// `information_schema` would list it.
    pub fn listing(&self) -> Vec<(String, String)> {
        self.columns
            .iter()
            .map(|c| (c.name.clone(), c.ty.value.trino_type()))
            .collect()
    }

    /// Whether every item was confirmed by a person.
    pub fn confirmed(&self) -> bool {
        let format = match &self.format {
            Format::Delimited { separator, quote } => separator.confirmed() && quote.confirmed(),
            Format::Sheet { sheet, first_row } => sheet.confirmed() && first_row.confirmed(),
        };
        format
            && self.encoding.confirmed()
            && self.header.confirmed()
            && self.columns.iter().all(|c| c.ty.confirmed())
    }

    /// Every item confirmed by `by` at `at` (the person saved the layout as
    /// shown).
    pub fn confirm_all(&mut self, by: &str, at: &str) {
        match &mut self.format {
            Format::Delimited { separator, quote } => {
                separator.confirm(by, at);
                quote.confirm(by, at);
            }
            Format::Sheet { sheet, first_row } => {
                sheet.confirm(by, at);
                first_row.confirm(by, at);
            }
        }
        self.encoding.confirm(by, at);
        self.header.confirm(by, at);
        for c in &mut self.columns {
            c.ty.confirm(by, at);
        }
    }
}

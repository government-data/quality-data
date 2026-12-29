//! A part's layout (decision 0114, points 5 and 7): how its bytes are read
//! and what its columns are, each item marked detected (with a confidence)
//! or confirmed by a person. The saved layout is the part's listing: its
//! columns and Trino types are what the map form reads like any table's.

use serde::{Deserialize, Serialize};

use crate::encoding::Encoding;
use crate::records_fixed::{Align, Control, LineEnd, Record, Role};
use crate::steps::Step;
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

impl<T: Default> Default for Item<T> {
    fn default() -> Self {
        Self::detected(T::default(), 0)
    }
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
        /// More sheets of the same columns read into the same table, after
        /// `sheet` (decision 0114, amendment of 2026-12-27, ruling 6).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        also: Vec<String>,
    },
    /// Fixed-width text (amendment of 2026-12-27, rulings 1–3): records are
    /// lines, each column cut by its `start`/`end` positions; `records`
    /// tells a header, trailer or skipped line from the detail lines.
    FixedWidth {
        #[serde(default)]
        line_end: Item<LineEnd>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        records: Vec<Record>,
    },
}

/// Where a column's text comes from.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColumnFrom {
    /// The record's field: its place in a delimited record or a sheet's
    /// row, its positions in a fixed-width line.
    #[default]
    Field,
    /// An earlier column's text, as its steps left it.
    Column { name: String },
    /// The sheet's name (a workbook) or the record type's (fixed width).
    Part,
    /// The date the file's name carries, by `pattern`
    /// (`ventas_{yyyyMMdd}.txt`); a reduced year (`EP205{yMMdd}`) reads
    /// from `base_year` on (see [`crate::NamePattern`]).
    FileDate {
        pattern: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        base_year: Option<i32>,
    },
    /// Always `value` (before the column's steps).
    Constant { value: String },
    /// A header record's field, from the file's metadata (the table's
    /// columns add one per header field; a person does not write it).
    Header { record: String, field: String },
}

impl ColumnFrom {
    fn is_field(&self) -> bool {
        *self == Self::Field
    }
}

/// One column: its name in the file (or `col_N`, or the one a person gave
/// it) and its type; where its text comes from, the positions a
/// fixed-width line holds it at (1-based, both included, as an annex writes
/// them) and the steps run on it before its type reads it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Column {
    pub name: String,
    #[serde(rename = "type")]
    pub ty: Item<ColumnType>,
    #[serde(default, skip_serializing_if = "ColumnFrom::is_field")]
    pub from: ColumnFrom,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<Step>,
    /// How a fixed-width field is padded: checked on a later file, so two
    /// versions of a plano that differ only there are told apart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub align: Option<Align>,
}

impl Column {
    /// A field column of `ty`, nothing else set.
    #[must_use]
    pub fn new(name: impl Into<String>, ty: Item<ColumnType>) -> Self {
        Self {
            name: name.into(),
            ty,
            from: ColumnFrom::Field,
            start: None,
            end: None,
            steps: Vec::new(),
            align: None,
        }
    }

    /// Whether the record's field holds it (not another source).
    #[must_use]
    pub fn is_field(&self) -> bool {
        self.from.is_field()
    }

    /// The text the fingerprint keeps of it: its name and type as before
    /// 2026-12-27, then what it set since.
    #[must_use]
    pub fn fingerprint_text(&self) -> String {
        let mut t = format!("({:?}, {})", self.name, self.ty.value.fingerprint_text());
        if !self.is_field()
            || self.start.is_some()
            || !self.steps.is_empty()
            || self.align.is_some()
        {
            t.push_str(&format!(
                " +{:?},{:?},{:?},{:?},{:?}",
                self.from, self.start, self.end, self.steps, self.align
            ));
        }
        t
    }
}

/// A part's layout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Layout {
    pub format: Format,
    pub encoding: Item<Encoding>,
    /// Whether the first record names the columns.
    pub header: Item<bool>,
    pub columns: Vec<Column>,
    /// Control totals checked against the header's metadata (amendment of
    /// 2026-12-27, ruling 3): a mismatch loads the file and raises a
    /// finding.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<Control>,
}

impl Layout {
    /// The separator and quote of a delimited layout (none for a sheet).
    pub fn delimiters(&self) -> (Option<char>, Option<char>) {
        match &self.format {
            Format::Delimited { separator, quote } => (separator.value, quote.value),
            Format::Sheet { .. } | Format::FixedWidth { .. } => (None, None),
        }
    }

    /// The sheets a workbook's layout reads, the first one first.
    pub fn sheets(&self) -> Vec<&str> {
        match &self.format {
            Format::Sheet { sheet, also, .. } => std::iter::once(sheet.value.as_str())
                .chain(also.iter().map(String::as_str))
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Whether it reads fixed-width lines.
    pub fn fixed_width(&self) -> bool {
        matches!(self.format, Format::FixedWidth { .. })
    }

    /// A fixed-width layout's record types (none for the others).
    pub fn records(&self) -> &[Record] {
        match &self.format {
            Format::FixedWidth { records, .. } => records,
            _ => &[],
        }
    }

    /// The columns the record's fields hold, in order.
    pub fn field_columns(&self) -> impl Iterator<Item = &Column> {
        self.columns.iter().filter(|c| c.is_field())
    }

    /// The names of [`Self::field_columns`]: those a file's header names.
    pub fn field_names(&self) -> Vec<&str> {
        self.field_columns().map(|c| c.name.as_str()).collect()
    }

    /// The table's columns: the layout's, then each field of a header
    /// record (the file's first line) as `<record>_<field>`, its value the
    /// file's metadata on every row (amendment of 2026-12-27, ruling 6).
    pub fn table_columns(&self) -> Vec<Column> {
        let mut out = self.columns.clone();
        for r in self.records().iter().filter(|r| r.role == Role::Header) {
            for f in &r.fields {
                let mut c = Column::new(format!("{}_{}", r.name, f.name), f.ty.clone());
                c.from = ColumnFrom::Header {
                    record: r.name.clone(),
                    field: f.name.clone(),
                };
                out.push(c);
            }
        }
        out
    }

    /// The sheet a workbook's layout reads, if it is one.
    pub fn sheet(&self) -> Option<&str> {
        match &self.format {
            Format::Sheet { sheet, .. } => Some(&sheet.value),
            _ => None,
        }
    }

    /// The table columns' names ([`Self::table_columns`]).
    pub fn names(&self) -> Vec<String> {
        self.table_columns().into_iter().map(|c| c.name).collect()
    }

    /// The part's listing: each table column with its Trino type, as
    /// `information_schema` would list it.
    pub fn listing(&self) -> Vec<(String, String)> {
        self.table_columns()
            .iter()
            .map(|c| (c.name.clone(), c.ty.value.trino_type()))
            .collect()
    }

    /// Whether every item was confirmed by a person.
    pub fn confirmed(&self) -> bool {
        let format = match &self.format {
            Format::Delimited { separator, quote } => separator.confirmed() && quote.confirmed(),
            Format::Sheet {
                sheet, first_row, ..
            } => sheet.confirmed() && first_row.confirmed(),
            Format::FixedWidth { line_end, .. } => line_end.confirmed(),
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
            Format::Sheet {
                sheet, first_row, ..
            } => {
                sheet.confirm(by, at);
                first_row.confirm(by, at);
            }
            Format::FixedWidth { line_end, records } => {
                line_end.confirm(by, at);
                for r in records {
                    for f in &mut r.fields {
                        f.ty.confirm(by, at);
                    }
                }
            }
        }
        self.encoding.confirm(by, at);
        self.header.confirm(by, at);
        for c in &mut self.columns {
            c.ty.confirm(by, at);
        }
    }

    /// The text a fingerprint keeps of what this amendment added (empty
    /// when the layout uses none of it, so earlier fingerprints stay).
    pub fn fingerprint_extra(&self) -> String {
        let mut t = String::new();
        if let Format::FixedWidth { line_end, records } = &self.format {
            t.push_str(&format!("\nfixed {:?}", line_end.value));
            for r in records {
                let fields: Vec<String> = r.fields.iter().map(Column::fingerprint_text).collect();
                t.push_str(&format!(
                    "\n{:?} {:?} {:?} {:?} {fields:?}",
                    r.name, r.role, r.when, r.width
                ));
            }
        }
        if let Format::Sheet { also, .. } = &self.format {
            if !also.is_empty() {
                t.push_str(&format!("\nalso {also:?}"));
            }
        }
        if !self.checks.is_empty() {
            t.push_str(&format!("\nchecks {:?}", self.checks));
        }
        t
    }
}

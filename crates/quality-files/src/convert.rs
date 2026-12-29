//! Rows under a layout (decision 0114, points 5 and 8): each record either
//! loads, typed, or goes to the rejects with its reason, never both and
//! never dropped; both carry where the record is in the original file.

use std::io::Read;

use serde::{Deserialize, Serialize};

use crate::cells::{self, Context, Failed};
use crate::codes::RejectReason;
use crate::layout::{Column, Layout};
use crate::matching::Plan;
use crate::records::{RawRecord, ReadError, Records};
use crate::records_fixed::{self as fixed, ControlResult, ControlTally, Metadata, Record, Role};
use crate::split::split;
use crate::types::Value;

/// The platform's columns a file adds beside `_cut` and `_load`, never
/// masked, never offered as fields.
pub const PROVENANCE: [&str; 4] = ["_file", "_sheet", "_line", "_offset"];

/// The file a record comes from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileRef {
    pub name: String,
    pub sha256: String,
    /// The sheet (Excel, Phase 2); `None` for a text file.
    pub sheet: Option<String>,
}

/// Where a row is in the original file: `_file` (name and SHA-256),
/// `_sheet`, `_line` (1-based, the header counted), `_offset` (byte
/// offset of the line; `None` for Excel and Parquet).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Provenance {
    pub file: String,
    pub sha256: String,
    pub sheet: Option<String>,
    pub line: u64,
    pub offset: Option<u64>,
}

/// A loaded row: one value per layout column, in the layout's order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub values: Vec<Value>,
    pub at: Provenance,
}

/// A rejected row: the first column that failed (none for a row-wide
/// reason), why, and the original text (the cell's, or the whole record's
/// for a row-wide reason). The text is a value of the entity: masked as its
/// column is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reject {
    pub at: Provenance,
    pub column: Option<String>,
    pub reason: RejectReason,
    pub text: String,
}

/// What became of one record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Loaded(Row),
    Rejected(Reject),
}

fn provenance(record: &RawRecord, file: &FileRef) -> Provenance {
    Provenance {
        file: file.name.clone(),
        sha256: file.sha256.clone(),
        sheet: file.sheet.clone(),
        line: record.line,
        offset: Some(record.offset),
    }
}

fn rejected(at: Provenance, column: Option<String>, reason: RejectReason, text: String) -> Outcome {
    Outcome::Rejected(Reject {
        at,
        column,
        reason,
        text,
    })
}

fn of_failed(at: Provenance, f: Failed) -> Outcome {
    rejected(at, Some(f.column), f.reason, f.text)
}

/// One delimited record under the table's columns and its file's plan.
fn delimited_row(
    (layout, table, plan): (&Layout, &[Column], &Plan),
    record: &RawRecord,
    file: &FileRef,
    meta: &Metadata,
) -> Outcome {
    let at = provenance(record, file);
    let Some(text) = layout.encoding.value.decode(&record.bytes) else {
        let lossy = String::from_utf8_lossy(&record.bytes).into_owned();
        return rejected(at, None, RejectReason::RowBadEncoding, lossy);
    };
    let (sep, quote) = layout.delimiters();
    let fields = split(&text, sep, quote);
    if fields.len() != plan.width {
        return rejected(at, None, RejectReason::RowFieldCount, text);
    }
    let mut field = |k: usize| {
        Ok(plan
            .positions
            .get(k)
            .map_or_else(String::new, |p| fields[*p].clone()))
    };
    let ctx = Context {
        part: None,
        file: &file.name,
        metadata: meta,
    };
    match cells::build(table, &mut field, &ctx) {
        Ok(values) => Outcome::Loaded(Row { values, at }),
        Err(f) => of_failed(at, f),
    }
}

/// One record under a layout and the plan its file was checked with (a
/// delimited record, or a fixed-width detail line).
pub fn convert_row(layout: &Layout, plan: &Plan, record: &RawRecord, file: &FileRef) -> Outcome {
    let table = layout.table_columns();
    let meta = Metadata::default();
    if layout.fixed_width() {
        let Some(text) = layout.encoding.value.decode(&record.bytes) else {
            let lossy = String::from_utf8_lossy(&record.bytes).into_owned();
            return rejected(
                provenance(record, file),
                None,
                RejectReason::RowBadEncoding,
                lossy,
            );
        };
        let chars: Vec<char> = text.chars().collect();
        return fixed_row(&table, None, (&chars, record), file, &meta);
    }
    delimited_row((layout, &table, plan), record, file, &meta)
}

/// A fixed-width detail line under the table's columns.
fn fixed_row(
    table: &[Column],
    record: Option<&Record>,
    (chars, raw): (&[char], &RawRecord),
    file: &FileRef,
    meta: &Metadata,
) -> Outcome {
    let at = provenance(raw, file);
    if record
        .and_then(|r| r.width)
        .is_some_and(|w| chars.len() != w as usize)
    {
        return rejected(at, None, RejectReason::RowWidth, String::new());
    }
    let fields: Vec<&Column> = table.iter().filter(|c| c.is_field()).collect();
    let mut field = |k: usize| {
        Ok(fields.get(k).map_or_else(String::new, |c| {
            fixed::cut(chars, c.start.unwrap_or(1), c.end.unwrap_or(0))
        }))
    };
    let ctx = Context {
        part: record.map(|r| r.name.as_str()),
        file: &file.name,
        metadata: meta,
    };
    match cells::build(table, &mut field, &ctx) {
        Ok(values) => Outcome::Loaded(Row { values, at }),
        Err(f) => of_failed(at, f),
    }
}

/// A header's or trailer's fields read into the file's metadata: each
/// field on its own, one that does not read kept as an error.
pub fn read_metadata(record: &Record, chars: &[char], file: &str, meta: &mut Metadata) {
    meta.seen.insert(record.name.clone());
    if record.width.is_some_and(|w| chars.len() != w as usize) {
        meta.errors
            .insert(record.name.clone(), RejectReason::RowWidth);
    }
    let mut texts: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
    for f in &record.fields {
        let raw = if f.is_field() {
            fixed::cut(chars, f.start.unwrap_or(1), f.end.unwrap_or(0))
        } else {
            match &f.from {
                crate::layout::ColumnFrom::Constant { value } => value.clone(),
                crate::layout::ColumnFrom::Part => record.name.clone(),
                crate::layout::ColumnFrom::Column { name } => {
                    texts.get(name).cloned().unwrap_or_default()
                }
                crate::layout::ColumnFrom::FileDate { pattern, base_year } => {
                    match cells::file_date(pattern, *base_year, file) {
                        Some(d) => crate::datefmt::render(d, crate::DateFormat::Iso),
                        None => String::new(),
                    }
                }
                _ => String::new(),
            }
        };
        let earlier = |n: &str| texts.get(n).cloned();
        let read = crate::steps::run(&f.steps, &raw, &earlier)
            .and_then(|t| f.ty.value.parse(&t).map(|v| (t, v)));
        let key = Metadata::key(&record.name, &f.name);
        match read {
            Ok((t, v)) => {
                texts.insert(f.name.clone(), t);
                meta.values.insert(key, v);
            }
            Err(r) => {
                meta.errors.insert(key, r);
            }
        }
    }
}

/// Counts of a conversion: `loaded + rejected == read`; `blank` lines are
/// not records; `other` are header, trailer and skipped records.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tally {
    pub read: u64,
    pub loaded: u64,
    pub rejected: u64,
    pub blank: u64,
    #[serde(default)]
    pub other: u64,
}

/// A whole file under its layout: its records in order, the header (when
/// the layout has one) and empty lines left out, with the counts so far;
/// a fixed-width file's header and trailer records read into its metadata
/// and its control totals counted.
#[derive(Debug)]
pub struct Conversion<'a, R> {
    records: Records<R>,
    layout: &'a Layout,
    plan: &'a Plan,
    file: &'a FileRef,
    table: Vec<Column>,
    header_due: bool,
    tally: Tally,
    meta: Metadata,
    controls: ControlTally,
    /// The next non-blank record, read ahead to know a line is the last.
    ahead: Option<Result<RawRecord, ReadError>>,
    first: bool,
}

/// Converts a file read from `src` (from its start).
pub fn convert<'a, R: Read>(
    src: R,
    layout: &'a Layout,
    plan: &'a Plan,
    file: &'a FileRef,
) -> Conversion<'a, R> {
    Conversion {
        records: Records::new(src, layout),
        layout,
        plan,
        file,
        table: layout.table_columns(),
        header_due: layout.header.value,
        tally: Tally::default(),
        meta: Metadata::default(),
        controls: ControlTally::new(&layout.checks),
        ahead: None,
        first: true,
    }
}

impl<R> Conversion<'_, R> {
    pub fn tally(&self) -> Tally {
        self.tally
    }

    /// The file's metadata (its header's and trailer's fields).
    pub fn metadata(&self) -> &Metadata {
        &self.meta
    }

    /// The layout's control totals against the metadata (call once the
    /// whole file was read).
    pub fn controls(&self) -> Vec<ControlResult> {
        let lines = self.tally.read + self.tally.other;
        self.controls
            .results(&self.layout.checks, &self.meta, lines)
    }

    fn count(&mut self, out: &Outcome) {
        self.tally.read += 1;
        match out {
            Outcome::Loaded(row) => {
                self.tally.loaded += 1;
                let names = &self.table;
                let get = |c: &str| {
                    names
                        .iter()
                        .position(|n| n.name == c)
                        .and_then(|i| row.values.get(i).cloned())
                };
                self.controls.add(Some(&get), row.at.line);
            }
            Outcome::Rejected(r) => {
                self.tally.rejected += 1;
                if r.reason != RejectReason::RowRecordUnknown {
                    self.controls.add(None, r.at.line);
                }
            }
        }
    }
}

impl<R: Read> Conversion<'_, R> {
    /// The next record that is not blank.
    fn next_filled(&mut self) -> Option<Result<RawRecord, ReadError>> {
        loop {
            match self.records.next()? {
                Ok(r) if r.bytes.is_empty() => self.tally.blank += 1,
                other => return Some(other),
            }
        }
    }

    /// A fixed-width line: metadata, skipped, or a detail row.
    fn fixed(&mut self, record: RawRecord, last: bool) -> Option<Outcome> {
        let first = std::mem::take(&mut self.first);
        let at = provenance(&record, self.file);
        let Some(text) = self.layout.encoding.value.decode(&record.bytes) else {
            let lossy = String::from_utf8_lossy(&record.bytes).into_owned();
            return Some(rejected(at, None, RejectReason::RowBadEncoding, lossy));
        };
        let chars: Vec<char> = text.chars().collect();
        let records = self.layout.records();
        let kind = fixed::classify(records, &chars, (first, last));
        let Ok(kind) = kind else {
            return Some(rejected(
                at,
                None,
                RejectReason::RowRecordUnknown,
                String::new(),
            ));
        };
        match kind.map(|r| r.role) {
            Some(Role::Header | Role::Trailer) => {
                let r = kind?;
                read_metadata(r, &chars, &self.file.name, &mut self.meta);
                self.tally.other += 1;
                None
            }
            Some(Role::Skip) => {
                self.tally.other += 1;
                None
            }
            _ => Some(fixed_row(
                &self.table,
                kind,
                (&chars, &record),
                self.file,
                &self.meta,
            )),
        }
    }
}

impl<R: Read> Iterator for Conversion<'_, R> {
    type Item = Result<Outcome, ReadError>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let record = match self.ahead.take().or_else(|| self.next_filled())? {
                Ok(r) => r,
                Err(e) => return Some(Err(e)),
            };
            if std::mem::take(&mut self.header_due) {
                continue;
            }
            let out = if self.layout.fixed_width() {
                let last = if fixed::needs_last(self.layout.records()) {
                    self.ahead = self.next_filled();
                    self.ahead.is_none()
                } else {
                    false
                };
                match self.fixed(record, last) {
                    Some(o) => o,
                    None => continue,
                }
            } else {
                delimited_row(
                    (self.layout, &self.table, self.plan),
                    &record,
                    self.file,
                    &self.meta,
                )
            };
            self.count(&out);
            return Some(Ok(out));
        }
    }
}

//! Workbooks (decision 0114, Phase 2): Excel (`.xlsx`, `.xls`) and
//! OpenDocument (`.ods`) read with calamine, a sheet a part. A sheet's
//! cells become the same text fields a delimited record's are, so its
//! layout's types, rejects and provenance are the text files' own:
//!
//! - a formula's cell reads the value the workbook saved with it; one with
//!   none (written by a program that does not calculate) is rejected
//!   `formula_without_value`;
//! - a date cell (an Excel serial number in a date's format) is written
//!   `yyyy-mm-dd` (`yyyy-mm-dd hh:mm:ss` with a time of day);
//! - a number is written as it is, with `.` for its decimals;
//! - each row's `_line` is its row in the sheet (1-based), `_sheet` its
//!   sheet, `_offset` none.
//!
//! The layout says the sheet and the row its table starts at (its header's
//! row, or its first row of data); the table's columns start at the first
//! column with a value at or below that row and end at the header's last
//! name (or the widest row without a header). Before calamine opens a zip
//! workbook its central directory is read and the whole refused
//! (`file_limits`) past [`MAX_UNZIPPED`] or [`MAX_ENTRIES`]: a small file
//! that inflates to gigabytes never reaches memory. A sheet past
//! [`MAX_CELLS`] is refused the same way.

use std::collections::BTreeMap;
use std::io::Cursor;

use calamine::{open_workbook_auto_from_rs, Data, Reader};

use crate::codes::{LayoutCode, RejectReason};
use crate::convert::{FileRef, Outcome, Provenance, Reject, Row, Tally};
use crate::detect::{header, names};
use crate::encoding::Encoding;
use crate::layout::{Column, Format, Item, Layout};
use crate::matching::{by_header_names, drift_of, Mismatch, Plan};
use crate::sniff::{binary_format, BinaryFormat};
use crate::types::kind;

/// The largest workbook read (bytes as stored).
pub const MAX_WORKBOOK: u64 = 256 << 20;

/// The most a zip workbook's entries may inflate to, together.
pub const MAX_UNZIPPED: u64 = 512 << 20;

/// The most entries a zip workbook may hold.
pub const MAX_ENTRIES: usize = 10_000;

/// The most cells a sheet read may hold (rows × columns).
pub const MAX_CELLS: usize = 20_000_000;

/// How many rows a sheet's start is looked for in.
const START_ROWS: usize = 50;

/// How many rows below its start a sheet's types are guessed from.
const SAMPLE_ROWS: usize = 2000;

/// One cell as the platform reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cell {
    /// Its value as text (empty: no value).
    Value(String),
    /// A formula with no value saved.
    NoValue,
}

impl Cell {
    fn text(&self) -> &str {
        match self {
            Self::Value(v) => v,
            Self::NoValue => "",
        }
    }

    fn is_empty(&self) -> bool {
        matches!(self, Self::Value(v) if v.trim().is_empty())
    }
}

/// A sheet's cells, row 1 first, column A first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sheet {
    pub name: String,
    pub rows: Vec<Vec<Cell>>,
}

/// A sheet as detection lists it: its name and how many rows hold a value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SheetInfo {
    pub name: String,
    pub rows: usize,
}

/// Whether `head` (a file's first bytes) is a workbook the platform reads.
#[must_use]
pub fn is_workbook(head: &[u8]) -> bool {
    matches!(
        binary_format(head),
        Some(BinaryFormat::Xlsx | BinaryFormat::Xls | BinaryFormat::Ods)
    )
}

/// The caps a workbook is read under, before calamine opens it.
fn guard(bytes: &[u8]) -> Result<(), LayoutCode> {
    guard_under(bytes, MAX_UNZIPPED)
}

fn guard_under(bytes: &[u8], max_unzipped: u64) -> Result<(), LayoutCode> {
    if bytes.len() as u64 > MAX_WORKBOOK {
        return Err(LayoutCode::FileLimits);
    }
    if !bytes.starts_with(b"PK") {
        return Ok(());
    }
    let mut zip =
        zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| LayoutCode::FileUnreadable)?;
    if zip.len() > MAX_ENTRIES {
        return Err(LayoutCode::FileLimits);
    }
    let mut total = 0u64;
    for i in 0..zip.len() {
        let entry = zip
            .by_index_raw(i)
            .map_err(|_| LayoutCode::FileUnreadable)?;
        total = total.saturating_add(entry.size());
        if total > max_unzipped {
            return Err(LayoutCode::FileLimits);
        }
    }
    Ok(())
}

type Book<'a> = calamine::Sheets<Cursor<&'a [u8]>>;

fn open(bytes: &[u8]) -> Result<Book<'_>, LayoutCode> {
    guard(bytes)?;
    open_workbook_auto_from_rs(Cursor::new(bytes)).map_err(|_| LayoutCode::FileUnreadable)
}

/// A workbook's sheets, in its order, with how many rows hold a value.
pub fn sheets(bytes: &[u8]) -> Result<Vec<SheetInfo>, LayoutCode> {
    let mut book = open(bytes)?;
    let mut out = Vec::new();
    for name in book.sheet_names() {
        let rows = read_in(&mut book, &name)?.map_or(0, |s| {
            s.rows
                .iter()
                .filter(|r| r.iter().any(|c| !c.is_empty()))
                .count()
        });
        out.push(SheetInfo { name, rows });
    }
    Ok(out)
}

/// The sheet `name` of a workbook; `None` when it has no such sheet.
pub fn read(bytes: &[u8], name: &str) -> Result<Option<Sheet>, LayoutCode> {
    let mut book = open(bytes)?;
    read_in(&mut book, name)
}

fn read_in(book: &mut Book<'_>, name: &str) -> Result<Option<Sheet>, LayoutCode> {
    if !book.sheet_names().iter().any(|n| n == name) {
        return Ok(None);
    }
    let range = book
        .worksheet_range(name)
        .map_err(|_| LayoutCode::FileUnreadable)?;
    let (height, width) = range.get_size();
    if height.saturating_mul(width) > MAX_CELLS {
        return Err(LayoutCode::FileLimits);
    }
    // Formulas only to tell a formula without a saved value from an empty
    // cell; a format that keeps none answers an empty range.
    let formulas = book.worksheet_formula(name).ok();
    let formula_at = |r: u32, c: u32| {
        formulas
            .as_ref()
            .and_then(|f| f.get_value((r, c)))
            .is_some_and(|f| !f.is_empty())
    };
    let Some((r0, c0)) = range.start() else {
        return Ok(Some(Sheet {
            name: name.to_owned(),
            rows: Vec::new(),
        }));
    };
    let mut rows: Vec<Vec<Cell>> = vec![Vec::new(); r0 as usize];
    for (i, row) in range.rows().enumerate() {
        let r = r0 + u32::try_from(i).unwrap_or(u32::MAX);
        let mut cells = vec![Cell::Value(String::new()); c0 as usize];
        for (j, data) in row.iter().enumerate() {
            let c = c0 + u32::try_from(j).unwrap_or(u32::MAX);
            cells.push(match data {
                Data::Empty if formula_at(r, c) => Cell::NoValue,
                d => Cell::Value(text_of(d)),
            });
        }
        rows.push(cells);
    }
    Ok(Some(Sheet {
        name: name.to_owned(),
        rows,
    }))
}

/// A cell's value as the platform reads it: dates `yyyy-mm-dd`, numbers
/// with `.` and no exponent for whole numbers.
fn text_of(d: &Data) -> String {
    match d {
        Data::Empty => String::new(),
        Data::String(s) | Data::DateTimeIso(s) | Data::DurationIso(s) => s.clone(),
        Data::Int(i) => i.to_string(),
        Data::Float(f) => number(*f),
        Data::Bool(b) => b.to_string(),
        Data::DateTime(dt) if dt.is_datetime() => match dt.as_datetime() {
            Some(t) if t.time() == chrono::NaiveTime::MIN => t.format("%Y-%m-%d").to_string(),
            Some(t) => t.format("%Y-%m-%d %H:%M:%S").to_string(),
            None => number(dt.as_f64()),
        },
        Data::DateTime(dt) => number(dt.as_f64()),
        Data::Error(e) => e.to_string(),
    }
}

fn number(f: f64) -> String {
    if f.fract() == 0.0 && f.abs() < 1e15 {
        format!("{f:.0}")
    } else {
        format!("{f}")
    }
}

/// What a person already said about a sheet, for [`detect`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SheetHints {
    /// The row the table starts at (1-based).
    pub first_row: Option<u32>,
    pub header: Option<bool>,
}

fn filled(row: &[Cell]) -> usize {
    row.iter().filter(|c| !c.is_empty()).count()
}

/// The row a sheet's table starts at (1-based), and how sure: the first
/// of its first rows with as many values as its rows most often have (a
/// title above a table has fewer).
fn start(sheet: &Sheet) -> (u32, u8) {
    let mut counts: BTreeMap<usize, usize> = BTreeMap::new();
    for r in sheet.rows.iter().filter(|r| filled(r) > 0) {
        *counts.entry(filled(r)).or_default() += 1;
    }
    let Some((&modal, _)) = counts.iter().max_by_key(|(n, h)| (**h, **n)) else {
        return (1, 0);
    };
    let at = sheet
        .rows
        .iter()
        .take(START_ROWS)
        .position(|r| filled(r) >= modal)
        .or_else(|| sheet.rows.iter().position(|r| filled(r) > 0))
        .unwrap_or(0);
    let titled = sheet.rows[..at].iter().any(|r| filled(r) > 0);
    (
        u32::try_from(at + 1).unwrap_or(1),
        if titled { 70 } else { 95 },
    )
}

/// A table's place in a sheet: its first column and its width.
fn bounds(rows: &[Vec<Cell>], has_header: bool) -> (usize, usize) {
    let left = rows
        .iter()
        .filter_map(|r| r.iter().position(|c| !c.is_empty()))
        .min()
        .unwrap_or(0);
    let last = |r: &Vec<Cell>| {
        r.iter()
            .rposition(|c| !matches!(c, Cell::Value(v) if v.trim().is_empty()))
    };
    let right = if has_header {
        rows.first().and_then(last)
    } else {
        rows.iter().filter_map(last).max()
    };
    match right {
        Some(r) if r >= left => (left, r + 1 - left),
        _ => (left, 0),
    }
}

/// A row cut to the table: `width` cells from `left` (missing ones empty).
fn cut(row: &[Cell], left: usize, width: usize) -> Vec<Cell> {
    (left..left + width)
        .map(|c| row.get(c).cloned().unwrap_or(Cell::Value(String::new())))
        .collect()
}

fn texts(rows: &[Vec<Cell>]) -> Vec<Vec<String>> {
    rows.iter()
        .map(|r| r.iter().map(|c| c.text().to_owned()).collect())
        .collect()
}

/// The sheet's rows from its table's start, empty rows left out of the
/// guess (as a text file's empty lines).
fn table(sheet: &Sheet, first_row: u32) -> Vec<Vec<Cell>> {
    sheet
        .rows
        .iter()
        .skip(first_row.saturating_sub(1) as usize)
        .filter(|r| filled(r) > 0)
        .take(SAMPLE_ROWS + 1)
        .cloned()
        .collect()
}

/// A layout guessed for a sheet: where its table starts, whether its first
/// row names the columns, the columns' names and types. Refused
/// `file_unreadable` for a sheet with no value.
pub fn detect(sheet: &Sheet, hints: SheetHints) -> Result<Layout, LayoutCode> {
    if sheet.rows.iter().all(|r| filled(r) == 0) {
        return Err(LayoutCode::FileUnreadable);
    }
    let first_row = match hints.first_row {
        Some(n) => Item::detected(n.max(1), 100),
        None => {
            let (n, c) = start(sheet);
            Item::detected(n, c)
        }
    };
    let rows = table(sheet, first_row.value);
    let header = match hints.header {
        Some(h) => Item::detected(h, 100),
        None => {
            // Guessed on the table's cells only (no empty column beside it).
            let (l, w) = bounds(&rows, false);
            let cells: Vec<Vec<Cell>> = rows.iter().map(|r| cut(r, l, w)).collect();
            header(&texts(&cells))
        }
    };
    let (left, width) = bounds(&rows, header.value);
    let rows: Vec<Vec<String>> =
        texts(&rows.iter().map(|r| cut(r, left, width)).collect::<Vec<_>>());
    let body = if header.value && !rows.is_empty() {
        &rows[1..]
    } else {
        &rows[..]
    };
    let columns = names(if header.value { rows.first() } else { None }, width)
        .into_iter()
        .enumerate()
        .map(|(c, name)| {
            let vals: Vec<&str> = body
                .iter()
                .filter_map(|r| r.get(c))
                .map(String::as_str)
                .collect();
            Column::new(name, kind(&vals))
        })
        .collect();
    Ok(Layout {
        format: Format::Sheet {
            sheet: Item::detected(sheet.name.clone(), 100),
            first_row,
            also: Vec::new(),
        },
        encoding: Item::detected(Encoding::Utf8, 100),
        header,
        columns,
        checks: Vec::new(),
    })
}

/// The sheet and first row a sheet layout reads.
fn place(layout: &Layout) -> Option<(&str, u32)> {
    match &layout.format {
        Format::Sheet {
            sheet, first_row, ..
        } => Some((&sheet.value, first_row.value)),
        _ => None,
    }
}

/// A later workbook against its part's saved sheet layout: the plan to
/// read it, or why not (`sheet_gone`: no sheet of that name; then as a
/// text file's header: columns gone, reordered).
pub fn check(saved: &Layout, sheet: Option<&Sheet>) -> Result<Plan, Mismatch> {
    let Some((_, first_row)) = place(saved) else {
        return Err(Mismatch::of(LayoutCode::LayoutMismatch));
    };
    let Some(sheet) = sheet else {
        return Err(Mismatch::of(LayoutCode::SheetGone));
    };
    let rows = table(sheet, first_row);
    if rows.is_empty() {
        return if saved.header.value {
            Err(Mismatch::of(LayoutCode::FileUnreadable))
        } else {
            Ok(Plan::of(saved))
        };
    }
    let (left, width) = bounds(&rows, saved.header.value);
    let rows = texts(&rows.iter().map(|r| cut(r, left, width)).collect::<Vec<_>>());
    let mut plan = if saved.header.value {
        by_header_names(saved, &rows[0], &rows)?
    } else if width == saved.field_columns().count() {
        Plan::of(saved)
    } else {
        return Err(Mismatch::of(LayoutCode::FileWidthChanged));
    };
    let body = if saved.header.value {
        &rows[1..]
    } else {
        &rows[..]
    };
    plan.drift = drift_of(saved, &plan, body);
    Ok(plan)
}

/// A sheet under its layout and plan: each row of its table (the header
/// and empty rows left out) loaded or rejected, with the counts so far.
#[derive(Debug)]
pub struct SheetConversion<'a> {
    sheet: &'a Sheet,
    table: Vec<Column>,
    plan: &'a Plan,
    file: &'a FileRef,
    left: usize,
    width: usize,
    at: usize,
    header_due: bool,
    tally: Tally,
}

/// Converts `sheet` under `layout` and `plan`.
pub fn convert<'a>(
    sheet: &'a Sheet,
    layout: &'a Layout,
    plan: &'a Plan,
    file: &'a FileRef,
) -> SheetConversion<'a> {
    let first_row = place(layout).map_or(1, |(_, r)| r);
    let rows = table(sheet, first_row);
    let (left, width) = bounds(&rows, layout.header.value);
    SheetConversion {
        sheet,
        table: layout.table_columns(),
        plan,
        file,
        left,
        width: width.max(plan.width),
        at: first_row.saturating_sub(1) as usize,
        header_due: layout.header.value,
        tally: Tally::default(),
    }
}

impl SheetConversion<'_> {
    pub fn tally(&self) -> Tally {
        self.tally
    }

    fn row(&self, i: usize, cells: &[Cell]) -> Outcome {
        let at = Provenance {
            file: self.file.name.clone(),
            sha256: self.file.sha256.clone(),
            sheet: Some(self.sheet.name.clone()),
            line: (i + 1) as u64,
            offset: None,
        };
        let mut field = |k: usize| {
            let cell = self
                .plan
                .positions
                .get(k)
                .and_then(|p| cells.get(*p))
                .cloned()
                .unwrap_or(Cell::Value(String::new()));
            match cell {
                Cell::Value(text) => Ok(text),
                Cell::NoValue => Err(RejectReason::FormulaWithoutValue),
            }
        };
        let meta = crate::records_fixed::Metadata::default();
        let ctx = crate::cells::Context {
            part: Some(&self.sheet.name),
            file: &self.file.name,
            metadata: &meta,
        };
        let values = match crate::cells::build(&self.table, &mut field, &ctx) {
            Ok(v) => v,
            Err(f) => {
                return Outcome::Rejected(Reject {
                    at,
                    column: Some(f.column),
                    reason: f.reason,
                    text: f.text,
                })
            }
        };
        Outcome::Loaded(Row { values, at })
    }
}

impl Iterator for SheetConversion<'_> {
    type Item = Outcome;

    fn next(&mut self) -> Option<Outcome> {
        loop {
            let i = self.at;
            let row = self.sheet.rows.get(i)?;
            self.at += 1;
            if filled(row) == 0 && !row.contains(&Cell::NoValue) {
                self.tally.blank += 1;
                continue;
            }
            if std::mem::take(&mut self.header_due) {
                continue;
            }
            let cells = cut(row, self.left, self.width);
            let out = self.row(i, &cells);
            self.tally.read += 1;
            match out {
                Outcome::Loaded(_) => self.tally.loaded += 1,
                Outcome::Rejected(_) => self.tally.rejected += 1,
            }
            return Some(out);
        }
    }
}

#[cfg(test)]
mod tests;

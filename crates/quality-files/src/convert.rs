//! Rows under a layout (decision 0114, points 5 and 8): each record either
//! loads, typed, or goes to the rejects with its reason, never both and
//! never dropped; both carry where the record is in the original file.

use std::io::Read;

use serde::{Deserialize, Serialize};

use crate::codes::RejectReason;
use crate::layout::Layout;
use crate::matching::Plan;
use crate::records::{RawRecord, ReadError, Records};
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

/// One record under a layout and the plan its file was checked with.
pub fn convert_row(layout: &Layout, plan: &Plan, record: &RawRecord, file: &FileRef) -> Outcome {
    let at = Provenance {
        file: file.name.clone(),
        sha256: file.sha256.clone(),
        sheet: file.sheet.clone(),
        line: record.line,
        offset: Some(record.offset),
    };
    let reject = |at, column: Option<&str>, reason, text: String| {
        Outcome::Rejected(Reject {
            at,
            column: column.map(str::to_owned),
            reason,
            text,
        })
    };
    let enc = layout.encoding.value;
    let Some(text) = enc.decode(&record.bytes) else {
        let lossy = String::from_utf8_lossy(&record.bytes).into_owned();
        return reject(at, None, RejectReason::RowBadEncoding, lossy);
    };
    let (sep, quote) = layout.delimiters();
    let fields = split(&text, sep, quote);
    if fields.len() != plan.width {
        return reject(at, None, RejectReason::RowFieldCount, text);
    }
    let mut values = Vec::with_capacity(layout.columns.len());
    for (col, &p) in layout.columns.iter().zip(&plan.positions) {
        match col.ty.value.parse(&fields[p]) {
            Ok(v) => values.push(v),
            Err(reason) => return reject(at, Some(&col.name), reason, fields[p].clone()),
        }
    }
    Outcome::Loaded(Row { values, at })
}

/// Counts of a conversion: `loaded + rejected == read`; `blank` lines are
/// not records.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tally {
    pub read: u64,
    pub loaded: u64,
    pub rejected: u64,
    pub blank: u64,
}

/// A whole file under its layout: its records in order, the header (when
/// the layout has one) and empty lines left out, with the counts so far.
#[derive(Debug)]
pub struct Conversion<'a, R> {
    records: Records<R>,
    layout: &'a Layout,
    plan: &'a Plan,
    file: &'a FileRef,
    header_due: bool,
    tally: Tally,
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
        header_due: layout.header.value,
        tally: Tally::default(),
    }
}

impl<R> Conversion<'_, R> {
    pub fn tally(&self) -> Tally {
        self.tally
    }
}

impl<R: Read> Iterator for Conversion<'_, R> {
    type Item = Result<Outcome, ReadError>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let record = match self.records.next()? {
                Ok(r) => r,
                Err(e) => return Some(Err(e)),
            };
            if record.bytes.is_empty() {
                self.tally.blank += 1;
                continue;
            }
            if std::mem::take(&mut self.header_due) {
                continue;
            }
            let out = convert_row(self.layout, self.plan, &record, self.file);
            self.tally.read += 1;
            match out {
                Outcome::Loaded(_) => self.tally.loaded += 1,
                Outcome::Rejected(_) => self.tally.rejected += 1,
            }
            return Some(Ok(out));
        }
    }
}

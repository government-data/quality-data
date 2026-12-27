//! A layout tried on a file's first bytes (decision 0114, amendment of
//! 2026-12-27, ruling 8): the same check and conversion a cut runs, its
//! first rows shown as text, its rejects with their reasons, the header's
//! metadata and the control totals over what the sample holds. Pure: the
//! layout dialog's preview and the converter cannot disagree.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::codes::{LayoutCode, RejectReason};
use crate::convert::{convert, FileRef, Outcome};
use crate::layout::Layout;
use crate::matching::check;
use crate::records_fixed::ControlResult;
use crate::types::display;

/// A rejected line of the sample.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PreviewReject {
    pub line: u64,
    pub column: Option<String>,
    pub reason: RejectReason,
    pub text: String,
}

/// What the layout makes of the sample.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Preview {
    /// The table's columns, in order.
    pub columns: Vec<String>,
    /// Up to `rows` loaded rows, each value as the platform shows it
    /// (empty for null).
    pub rows: Vec<Vec<String>>,
    /// Up to `rows` rejects.
    pub rejects: Vec<PreviewReject>,
    pub loaded: u64,
    pub rejected: u64,
    /// The header's and trailer's fields read.
    pub metadata: BTreeMap<String, String>,
    /// Metadata fields that did not read, and why.
    pub metadata_errors: BTreeMap<String, RejectReason>,
    /// The control totals over the sample (a sample cut short disagrees
    /// with a whole file's header: the cut checks the whole file).
    pub controls: Vec<ControlResult>,
    /// Whether the sample ended before the file did.
    pub partial: bool,
}

fn empty(layout: &Layout, partial: bool) -> Preview {
    Preview {
        columns: layout.names(),
        rows: Vec::new(),
        rejects: Vec::new(),
        loaded: 0,
        rejected: 0,
        metadata: BTreeMap::new(),
        metadata_errors: BTreeMap::new(),
        controls: Vec::new(),
        partial,
    }
}

fn take(out: &mut Preview, o: Outcome, rows: usize) {
    match o {
        Outcome::Loaded(r) => {
            out.loaded += 1;
            if out.rows.len() < rows {
                out.rows.push(r.values.iter().map(display).collect());
            }
        }
        Outcome::Rejected(r) => {
            out.rejected += 1;
            if out.rejects.len() < rows {
                out.rejects.push(PreviewReject {
                    line: r.at.line,
                    column: r.column,
                    reason: r.reason,
                    text: r.text,
                });
            }
        }
    }
}

/// A workbook under its layout: every sheet it reads (the first, then
/// the others), as the converter reads them.
pub fn preview_workbook(
    layout: &Layout,
    bytes: &[u8],
    file: &FileRef,
    rows: usize,
) -> Result<Preview, LayoutCode> {
    let mut out = empty(layout, false);
    for name in layout.sheets() {
        let sheet = crate::sheet::read(bytes, name)?.ok_or(LayoutCode::SheetGone)?;
        let plan = crate::sheet::check(layout, Some(&sheet)).map_err(|m| m.code)?;
        let f = FileRef {
            sheet: Some(name.to_owned()),
            ..file.clone()
        };
        for o in crate::sheet::convert(&sheet, layout, &plan, &f) {
            take(&mut out, o, rows);
        }
    }
    Ok(out)
}

/// The layout over `sample`, refused with the code a cut would give when
/// the file does not match it.
pub fn preview(
    layout: &Layout,
    sample: &[u8],
    file: &FileRef,
    rows: usize,
    partial: bool,
) -> Result<Preview, LayoutCode> {
    let plan = check(layout, sample).map_err(|m| m.code)?;
    let mut c = convert(sample, layout, &plan, file);
    let mut out = empty(layout, partial);
    for o in c.by_ref() {
        // A sample cut in the middle of a record ends the preview.
        let Ok(o) = o else { break };
        take(&mut out, o, rows);
    }
    out.metadata = c.metadata().shown();
    out.metadata_errors = c.metadata().errors.clone();
    out.controls = c.controls();
    Ok(out)
}

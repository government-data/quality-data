//! A later file against its part's saved layout (decision 0114, point 9),
//! checked over its first bytes before anything is read: the plan to read
//! it, or the typed reason the cut fails. A new named column is allowed and
//! listed, as a new SQL column is; a column whose values no longer parse is
//! not a failure (its rows will be rejects) but is named as drift.

use std::collections::BTreeMap;

use crate::codes::LayoutCode;
use crate::detect::{header, names, sample_records};
use crate::encoding::{encoding, sample_text, Encoding};
use crate::layout::Layout;
use crate::types::ColumnType;

/// How to read a file that matches its layout: where each of the layout's
/// columns is among the file's fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// The field each layout column is read from, in the layout's order
    /// (strictly increasing).
    pub positions: Vec<usize>,
    /// Fields per record in this file.
    pub width: usize,
    /// Named columns of the file the layout does not have.
    pub new_columns: Vec<String>,
    /// Typed columns whose sampled values mostly fail their type.
    pub drift: Vec<String>,
}

impl Plan {
    /// A file exactly as its layout: every column in its place.
    pub fn of(layout: &Layout) -> Self {
        let n = layout.field_columns().count();
        Self {
            positions: (0..n).collect(),
            width: n,
            new_columns: Vec::new(),
            drift: Vec::new(),
        }
    }
}

/// Why a file does not match its layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mismatch {
    pub code: LayoutCode,
    /// For `layout_mismatch`: `encoding`, `separator` or `header`.
    pub item: Option<&'static str>,
    /// The columns concerned (gone, or out of order).
    pub columns: Vec<String>,
}

impl Mismatch {
    pub(crate) fn of(code: LayoutCode) -> Self {
        Self {
            code,
            item: None,
            columns: Vec::new(),
        }
    }

    fn layout(item: &'static str) -> Self {
        Self {
            item: Some(item),
            ..Self::of(LayoutCode::LayoutMismatch)
        }
    }
}

/// Checks a later file's first bytes against the saved layout. An empty
/// file (no byte, or a BOM and empty lines only) has no rows and no header
/// to check: it loads none.
pub fn check(saved: &Layout, sample: &[u8]) -> Result<Plan, Mismatch> {
    if empty(sample) {
        return Ok(Plan::of(saved));
    }
    let enc = saved.encoding.value;
    let found = encoding(sample).value;
    let body = sample.strip_prefix(found.bom()).unwrap_or(sample);
    if !enc.admits(found, body.is_ascii()) {
        return Err(Mismatch::layout("encoding"));
    }
    let text = sample_text(sample, enc).ok_or(Mismatch::layout("encoding"))?;
    if text.contains('\0') {
        return Err(Mismatch::of(LayoutCode::FileUnreadable));
    }
    if saved.fixed_width() {
        return crate::matching_fixed::check(saved, &text, sample);
    }
    let (sep, _) = saved.delimiters();
    let rows = sample_records(&text, sep);
    let mut plan = match (saved.header.value, rows.first()) {
        (true, None) => return Err(Mismatch::of(LayoutCode::FileUnreadable)),
        (false, None) => return Ok(Plan::of(saved)),
        (true, Some(first)) => by_header_names(saved, first, &rows)?,
        (false, Some(_)) => by_width(saved, &rows)?,
    };
    let body = if saved.header.value {
        &rows[1..]
    } else {
        &rows[..]
    };
    plan.drift = drift_of(saved, &plan, body);
    Ok(plan)
}

/// Nothing but a BOM and empty lines (`\n` or `\r\n` each), in any
/// encoding the platform reads: no record for [`crate::Records`] to cut.
fn empty(sample: &[u8]) -> bool {
    let (enc, body) = [Encoding::Utf16Le, Encoding::Utf16Be, Encoding::Utf8Bom]
        .into_iter()
        .find_map(|e| sample.strip_prefix(e.bom()).map(|b| (e, b)))
        .unwrap_or((Encoding::Utf8, sample));
    if body.len() % enc.unit() != 0 {
        return false;
    }
    let units: Vec<u16> = (0..body.len())
        .step_by(enc.unit())
        .map(|i| enc.unit_at(body, i))
        .collect();
    units
        .split(|u| *u == u16::from(b'\n'))
        .all(|line| line.is_empty() || line == [u16::from(b'\r')])
}

fn separator_changed(saved: &Layout, width: usize) -> bool {
    width == 1 && saved.field_columns().count() > 1
}

pub(crate) fn by_header_names(
    saved: &Layout,
    first: &[String],
    rows: &[Vec<String>],
) -> Result<Plan, Mismatch> {
    let known = saved.field_names();
    let one_known = first.len() == 1 && known.contains(&first[0].trim());
    if separator_changed(saved, first.len()) && !one_known {
        return Err(Mismatch::layout("separator"));
    }
    let file = names(Some(&first.to_vec()), first.len());
    let at: BTreeMap<&str, usize> = file
        .iter()
        .enumerate()
        .map(|(i, n)| (n.as_str(), i))
        .collect();
    let gone: Vec<String> = known
        .iter()
        .filter(|n| !at.contains_key(*n))
        .map(|n| (*n).to_owned())
        .collect();
    if gone.len() == known.len() && !header(rows).value {
        return Err(Mismatch::layout("header"));
    }
    if !gone.is_empty() {
        return Err(Mismatch {
            columns: gone,
            ..Mismatch::of(LayoutCode::SourceColumnGone)
        });
    }
    let positions: Vec<usize> = known.iter().map(|n| at[n]).collect();
    let moved: Vec<String> = known
        .iter()
        .zip(&positions)
        .enumerate()
        .filter(|(i, (_, p))| {
            positions[..*i].iter().any(|q| q > p) || positions[i + 1..].iter().any(|q| q < p)
        })
        .map(|(_, (n, _))| (*n).to_owned())
        .collect();
    if !moved.is_empty() {
        return Err(Mismatch {
            columns: moved,
            ..Mismatch::of(LayoutCode::FileColumnsReordered)
        });
    }
    let new_columns = file
        .iter()
        .filter(|n| !known.contains(&n.as_str()))
        .cloned()
        .collect();
    Ok(Plan {
        positions,
        width: file.len(),
        new_columns,
        drift: Vec::new(),
    })
}

fn by_width(saved: &Layout, rows: &[Vec<String>]) -> Result<Plan, Mismatch> {
    let mut counts: BTreeMap<usize, usize> = BTreeMap::new();
    for r in rows {
        *counts.entry(r.len()).or_default() += 1;
    }
    let width = counts
        .iter()
        .max_by_key(|(n, h)| (**h, **n))
        .map_or(0, |(n, _)| *n);
    if separator_changed(saved, width) {
        return Err(Mismatch::layout("separator"));
    }
    if width != saved.field_columns().count() {
        return Err(Mismatch::of(LayoutCode::FileWidthChanged));
    }
    if header_appeared(saved, rows) {
        return Err(Mismatch::layout("header"));
    }
    Ok(Plan::of(saved))
}

/// A first record whose typed cells fail their types while at least 90 %
/// of the records below parse them: a header the layout does not have.
fn header_appeared(saved: &Layout, rows: &[Vec<String>]) -> bool {
    let Some((first, rest)) = rows.split_first() else {
        return false;
    };
    let fields: Vec<&crate::layout::Column> = saved.field_columns().collect();
    let typed = |c: &usize| fields[*c].ty.value != ColumnType::TEXT;
    let fails = |r: &Vec<String>, c: usize| {
        r.get(c)
            .is_none_or(|v| fields[c].ty.value.parse(v).is_err())
    };
    let cols: Vec<usize> = (0..fields.len())
        .filter(typed)
        .filter(|c| fails(first, *c))
        .collect();
    !cols.is_empty()
        && !rest.is_empty()
        && cols
            .iter()
            .all(|c| rest.iter().filter(|r| !fails(r, *c)).count() * 10 >= rest.len() * 9)
}

pub(crate) fn drift_of(saved: &Layout, plan: &Plan, body: &[Vec<String>]) -> Vec<String> {
    saved
        .field_columns()
        .zip(&plan.positions)
        .filter(|(c, _)| c.ty.value != ColumnType::TEXT && c.steps.is_empty())
        .filter(|(c, p)| {
            let vals: Vec<&str> = body
                .iter()
                .filter_map(|r| r.get(**p))
                .map(|v| v.trim())
                .filter(|v| !v.is_empty())
                .collect();
            let bad = vals.iter().filter(|v| c.ty.value.parse(v).is_err()).count();
            !vals.is_empty() && bad * 2 > vals.len()
        })
        .map(|(c, _)| c.name.clone())
        .collect()
}

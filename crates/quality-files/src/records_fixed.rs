//! Fixed-width files (decision 0114, amendment of 2026-12-27, rulings 1–3):
//! a line's fields cut by 1-based positions, record types told apart by the
//! line's place (first, last) or a slice's value, a header or trailer
//! record read into the file's metadata (typed, one per file, never a
//! table) and the control totals the layout declares checked against it.
//! Pure.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::hash::{Hash, Hasher};

use serde::{Deserialize, Serialize};

use crate::codes::RejectReason;
use crate::layout::Column;
use crate::types::{display, Value};

/// How a file's lines end, as declared.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LineEnd {
    /// Either (`\r\n` or `\n`).
    #[default]
    Any,
    /// Windows' `\r\n`.
    Crlf,
    /// `\n` alone.
    Lf,
}

/// How a fixed-width field is padded to its width.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Align {
    /// Zeros on the left (`000123`).
    ZerosLeft,
    /// Spaces on the right (`ABC   `).
    SpacesRight,
    /// Spaces on the left (`   123`).
    SpacesLeft,
}

impl Align {
    /// Whether a field's text is padded this way (an unpadded text, as
    /// wide as its field, is).
    #[must_use]
    pub fn fits(self, text: &str) -> bool {
        match self {
            Self::ZerosLeft => !text.starts_with(' ') && !text.ends_with(' '),
            Self::SpacesRight => !text.starts_with(' ') && !text.starts_with('0'),
            Self::SpacesLeft => !text.ends_with(' ') && !text.starts_with('0'),
        }
    }
}

/// What a record type is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// The file's metadata, at its start: its fields are also the table's
    /// columns (`<record>_<field>`), the same on every row.
    Header,
    /// The file's metadata, at its end.
    Trailer,
    /// The table's rows: the layout's columns.
    Detail,
    /// Lines left out (blank trailers, totals rows): counted, not read.
    Skip,
}

/// A line's place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Line {
    First,
    Last,
}

/// How a record type's lines are told.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum When {
    /// The file's first or last line (blank lines aside).
    Line(Line),
    /// The characters `start..=end` (1-based) are `equals`.
    Slice {
        start: u32,
        end: u32,
        equals: String,
    },
}

/// A record type of a fixed-width file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    pub name: String,
    pub role: Role,
    /// None: every line no other record type takes (a detail's default).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<When>,
    /// A header's or trailer's fields (a detail's are the layout's columns).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<Column>,
    /// Its lines' width in characters, when the annex fixes it: a later
    /// file whose lines differ is another plano (another version).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
}

/// What a control total counts over the detail records.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum ControlKind {
    /// Detail records (loaded or rejected), or, `of: lines`, every line of
    /// the file that is not blank: header, trailer and skipped lines too,
    /// as a trailer that counts the whole file says it.
    Count {
        #[serde(default, skip_serializing_if = "CountOf::is_detail")]
        of: CountOf,
    },
    /// The sum of a numeric column over the loaded rows.
    Sum { column: String },
    /// Distinct values of a column over the loaded rows.
    Distinct { column: String },
    /// A column numbering the detail records 1, 2, 3… in order.
    Sequence { column: String },
}

/// What a count control counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CountOf {
    /// The detail records.
    #[default]
    Detail,
    /// Every line that is not blank.
    Lines,
}

impl CountOf {
    #[must_use]
    pub fn is_detail(&self) -> bool {
        *self == Self::Detail
    }
}

impl ControlKind {
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::Count { .. } => "count",
            Self::Sum { .. } => "sum",
            Self::Distinct { .. } => "distinct",
            Self::Sequence { .. } => "sequence",
        }
    }

    /// The detail column it reads, if any.
    #[must_use]
    pub fn column(&self) -> Option<&str> {
        match self {
            Self::Count { .. } => None,
            Self::Sum { column } | Self::Distinct { column } | Self::Sequence { column } => {
                Some(column)
            }
        }
    }
}

/// A control total: what it counts and the header's (or trailer's) field
/// that must equal it (a sequence may have none: then only its order).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Control {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    #[serde(flatten)]
    pub kind: ControlKind,
}

/// A control total checked: what the metadata said, what the rows give.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControlResult {
    pub name: String,
    pub kind: String,
    pub field: Option<String>,
    /// The metadata's value, shown; none when the field was not read.
    pub expected: Option<String>,
    pub found: String,
    pub ok: bool,
}

/// The characters `start..=end` (1-based) of a line, as many as it has.
#[must_use]
pub fn cut(chars: &[char], start: u32, end: u32) -> String {
    let s = (start as usize).saturating_sub(1).min(chars.len());
    let e = (end as usize).min(chars.len()).max(s);
    chars[s..e].iter().collect()
}

/// No record type takes a line (a detail is declared with a selector the
/// line does not meet).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoRecordType;

/// A detail record's loaded values, by column name.
pub type RowValues<'a> = &'a dyn Fn(&str) -> Option<Value>;

/// The record type of a line: by its place first, then by a slice's
/// value, then the detail without a selector.
pub fn classify<'a>(
    records: &'a [Record],
    chars: &[char],
    (first, last): (bool, bool),
) -> Result<Option<&'a Record>, NoRecordType> {
    let by_line = records.iter().find(|r| match &r.when {
        Some(When::Line(Line::First)) => first,
        Some(When::Line(Line::Last)) => last,
        _ => false,
    });
    if let Some(r) = by_line {
        return Ok(Some(r));
    }
    let by_slice = records.iter().find(|r| match &r.when {
        Some(When::Slice { start, end, equals }) => cut(chars, *start, *end) == *equals,
        _ => false,
    });
    if let Some(r) = by_slice {
        return Ok(Some(r));
    }
    let details: Vec<&Record> = records.iter().filter(|r| r.role == Role::Detail).collect();
    match details.iter().find(|r| r.when.is_none()) {
        Some(r) => Ok(Some(r)),
        None if details.is_empty() => Ok(None),
        None => Err(NoRecordType),
    }
}

/// Whether a record type needs to know the file's last line.
#[must_use]
pub fn needs_last(records: &[Record]) -> bool {
    records
        .iter()
        .any(|r| r.when == Some(When::Line(Line::Last)))
}

/// A file's metadata: its header's and trailer's fields, typed, and those
/// that did not read (a finding, never a reject: the file is not a row).
/// Each field is keyed by its record type and name, `<record>.<field>`
/// ([`Metadata::key`]): a header and a trailer may each have a `total`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Metadata {
    pub values: BTreeMap<String, Value>,
    /// A field that did not read (`<record>.<field>`), or a record whose
    /// lines are not its width (`<record>`), and why.
    pub errors: BTreeMap<String, RejectReason>,
    /// The record types met (`header`, `trailer` by name).
    pub seen: BTreeSet<String>,
}

impl Metadata {
    /// A field's key: its record type's name and its own (record types'
    /// names are plain, so the dot parts them).
    #[must_use]
    pub fn key(record: &str, field: &str) -> String {
        format!("{record}.{field}")
    }

    /// A field's value by its key, or, as a layout saved before fields
    /// were keyed by record names it (`total`), by its name alone when one
    /// record type only has a field of that name.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&Value> {
        if let Some(v) = self.values.get(name) {
            return Some(v);
        }
        if name.contains('.') {
            return None;
        }
        let suffix = format!(".{name}");
        let mut found = self.values.iter().filter(|(k, _)| k.ends_with(&suffix));
        match (found.next(), found.next()) {
            (Some((_, v)), None) => Some(v),
            _ => None,
        }
    }

    /// Each field as the platform shows it.
    #[must_use]
    pub fn shown(&self) -> BTreeMap<String, String> {
        self.values
            .iter()
            .map(|(k, v)| (k.clone(), display(v)))
            .collect()
    }
}

/// Hash of a value, for distinct counts kept small.
fn digest(v: &Value) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    v.hash(&mut h);
    h.finish()
}

/// A decimal or integer as (unscaled, scale).
fn number(v: &Value) -> Option<(i128, u8)> {
    match v {
        Value::Integer(i) => Some((i128::from(*i), 0)),
        Value::Decimal { unscaled, scale } => Some((*unscaled, *scale)),
        _ => None,
    }
}

/// Two numbers at the larger scale, compared.
fn same_number(a: (i128, u8), b: (i128, u8)) -> bool {
    let s = a.1.max(b.1);
    let up = |(v, sc): (i128, u8)| v.checked_mul(10i128.checked_pow(u32::from(s - sc))?);
    up(a).is_some() && up(a) == up(b)
}

fn shown_number((v, s): (i128, u8)) -> String {
    display(&Value::Decimal {
        unscaled: v,
        scale: s,
    })
}

/// The counts the controls need, kept as the detail records go by.
#[derive(Debug, Clone, Default)]
pub struct ControlTally {
    count: u64,
    sums: BTreeMap<String, (i128, u8)>,
    distinct: BTreeMap<String, HashSet<u64>>,
    /// Per column: the next number expected, or the line it broke at.
    sequence: BTreeMap<String, Result<i64, u64>>,
}

impl ControlTally {
    /// A tally for `controls` over a table of `columns`.
    #[must_use]
    pub fn new(controls: &[Control]) -> Self {
        let mut t = Self::default();
        for c in controls {
            match &c.kind {
                ControlKind::Count { .. } => {}
                ControlKind::Sum { column } => {
                    t.sums.insert(column.clone(), (0, 0));
                }
                ControlKind::Distinct { column } => {
                    t.distinct.insert(column.clone(), HashSet::new());
                }
                ControlKind::Sequence { column } => {
                    t.sequence.insert(column.clone(), Ok(1));
                }
            }
        }
        t
    }

    /// One detail record: its loaded values by column name (none when it
    /// went to the rejects), and its line.
    pub fn add(&mut self, row: Option<RowValues<'_>>, line: u64) {
        self.count += 1;
        for (column, seq) in &mut self.sequence {
            let got = row.and_then(|r| r(column));
            if let Ok(next) = seq {
                *seq = match got {
                    Some(Value::Integer(i)) if i == *next => Ok(*next + 1),
                    _ => Err(line),
                };
            }
        }
        let Some(row) = row else { return };
        for (column, sum) in &mut self.sums {
            if let Some(n) = row(column).as_ref().and_then(number) {
                let s = sum.1.max(n.1);
                let up = |(v, sc): (i128, u8)| v.saturating_mul(10i128.pow(u32::from(s - sc)));
                *sum = (up(*sum).saturating_add(up(n)), s);
            }
        }
        for (column, set) in &mut self.distinct {
            if let Some(v) = row(column).filter(|v| *v != Value::Null) {
                set.insert(digest(&v));
            }
        }
    }

    /// Each control against the metadata; `lines`: the file's lines that
    /// are not blank (what `of: lines` counts).
    #[must_use]
    pub fn results(&self, controls: &[Control], meta: &Metadata, lines: u64) -> Vec<ControlResult> {
        controls
            .iter()
            .map(|c| {
                let expected = c.field.as_ref().and_then(|f| meta.get(f));
                let found: (i128, u8) = match &c.kind {
                    ControlKind::Count {
                        of: CountOf::Detail,
                    } => (i128::from(self.count), 0),
                    ControlKind::Count { of: CountOf::Lines } => (i128::from(lines), 0),
                    ControlKind::Sum { column } => self.sums.get(column).copied().unwrap_or((0, 0)),
                    ControlKind::Distinct { column } => {
                        (self.distinct.get(column).map_or(0, |s| s.len() as i128), 0)
                    }
                    ControlKind::Sequence { column } => match self.sequence.get(column) {
                        Some(Ok(next)) => (i128::from(*next - 1), 0),
                        _ => (-1, 0),
                    },
                };
                let in_order = !matches!(
                    (&c.kind, c.kind.column().and_then(|k| self.sequence.get(k))),
                    (ControlKind::Sequence { .. }, Some(Err(_)))
                );
                let matches = match (&c.field, expected.and_then(number)) {
                    (None, _) => true,
                    (Some(_), Some(e)) => same_number(e, found),
                    (Some(_), None) => false,
                };
                let shown = match (&c.kind, c.kind.column().and_then(|k| self.sequence.get(k))) {
                    (ControlKind::Sequence { .. }, Some(Err(line))) => format!("line {line}"),
                    _ => shown_number(found),
                };
                ControlResult {
                    name: c.name.clone(),
                    kind: c.kind.code().into(),
                    field: c.field.clone(),
                    expected: expected.map(display),
                    found: shown,
                    ok: in_order && matches,
                }
            })
            .collect()
    }
}

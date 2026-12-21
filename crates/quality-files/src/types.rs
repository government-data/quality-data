//! Column types, their cells and their detection (decision 0114, point 7):
//! integer, decimal with `.` or `,` (and a thousands mark), date
//! `dd/mm/yyyy` / `yyyy-mm-dd` / `yyyymmdd`, text. Leading zeros keep a
//! code as text. An empty cell is null whatever the type.

use serde::{Deserialize, Serialize};

use crate::codes::RejectReason;
use crate::dates::{civil, days};
use crate::layout::Item;

/// How a date is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DateFormat {
    /// `dd/mm/yyyy`, the common form in Colombia.
    Dmy,
    /// `yyyy-mm-dd`.
    Iso,
    /// `yyyymmdd`.
    Compact,
}

impl DateFormat {
    pub const ALL: [Self; 3] = [Self::Dmy, Self::Iso, Self::Compact];
}

/// A column's type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum ColumnType {
    /// A signed 64-bit integer.
    Integer,
    /// A decimal written with `point` (`.` or `,`), optionally grouped in
    /// thousands by `grouping`; `scale` digits after the point at most.
    Decimal {
        point: char,
        grouping: Option<char>,
        scale: u8,
    },
    Date {
        format: DateFormat,
    },
    /// Text, at most `max_chars` characters when bronze's type says so.
    Text {
        max_chars: Option<u32>,
    },
}

/// A cell read under its column's type.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Value {
    Null,
    Integer(i64),
    /// `unscaled / 10^scale`, the column's scale.
    Decimal {
        unscaled: i128,
        scale: u8,
    },
    /// Days since 1970-01-01 (Parquet's `date`).
    Date(i32),
    Text(String),
}

/// The most digits a decimal keeps (Trino's and Parquet's 38).
pub const DECIMAL_PRECISION: u8 = 38;

impl ColumnType {
    /// Plain text.
    pub const TEXT: Self = Self::Text { max_chars: None };

    /// Its type in Trino's listing.
    pub fn trino_type(&self) -> String {
        match self {
            Self::Integer => "bigint".into(),
            Self::Decimal { scale, .. } => format!("decimal({DECIMAL_PRECISION},{scale})"),
            Self::Date { .. } => "date".into(),
            Self::Text { max_chars: None } => "varchar".into(),
            Self::Text { max_chars: Some(n) } => format!("varchar({n})"),
        }
    }

    /// One cell as this type, or why it is not one.
    pub fn parse(&self, cell: &str) -> Result<Value, RejectReason> {
        if let Self::Text { max_chars } = self {
            return match max_chars {
                _ if cell.is_empty() => Ok(Value::Null),
                Some(n) if cell.chars().count() > *n as usize => Err(RejectReason::ValueTooLong),
                _ => Ok(Value::Text(cell.to_owned())),
            };
        }
        let cell = cell.trim();
        if cell.is_empty() {
            return Ok(Value::Null);
        }
        match *self {
            Self::Integer => integer(cell)
                .map(Value::Integer)
                .ok_or(RejectReason::ValueNotInteger),
            Self::Decimal {
                point,
                grouping,
                scale,
            } => decimal(cell, point, grouping, scale)
                .map(|unscaled| Value::Decimal { unscaled, scale })
                .ok_or(RejectReason::ValueNotDecimal),
            Self::Date { format } => date(cell, format)
                .map(Value::Date)
                .ok_or(RejectReason::ValueNotDate),
            Self::Text { .. } => unreachable!("handled above"),
        }
    }

    /// A value written as a file of this type writes it (no grouping);
    /// `parse(render(v)) == v` for every value of the type.
    pub fn render(&self, v: &Value) -> String {
        match (self, v) {
            (_, Value::Null) => String::new(),
            (_, Value::Integer(i)) => i.to_string(),
            (Self::Decimal { point, .. }, Value::Decimal { unscaled, scale }) => {
                let s = *scale as u32;
                let p = 10i128.pow(s);
                let sign = if *unscaled < 0 { "-" } else { "" };
                let (int, frac) = (
                    unscaled.unsigned_abs() / p as u128,
                    unscaled.unsigned_abs() % p as u128,
                );
                match s {
                    0 => format!("{sign}{int}"),
                    _ => format!("{sign}{int}{point}{frac:0w$}", w = s as usize),
                }
            }
            (Self::Date { format }, Value::Date(d)) => {
                let (y, m, dd) = civil(*d);
                match format {
                    DateFormat::Dmy => format!("{dd:02}/{m:02}/{y:04}"),
                    DateFormat::Iso => format!("{y:04}-{m:02}-{dd:02}"),
                    DateFormat::Compact => format!("{y:04}{m:02}{dd:02}"),
                }
            }
            (_, Value::Text(t)) => t.clone(),
            (_, other) => format!("{other:?}"),
        }
    }
}

/// An integer: optional sign, digits, within i64.
fn integer(s: &str) -> Option<i64> {
    let digits = s.strip_prefix(['-', '+']).unwrap_or(s);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

/// A decimal's unscaled value at `scale`: optional sign, an integer part
/// (grouped by threes when `grouping` is given and present), optionally the
/// point and at most `scale` digits (more only when they are zeros).
fn decimal(s: &str, point: char, grouping: Option<char>, scale: u8) -> Option<i128> {
    let (negative, body) = match s.strip_prefix('-') {
        Some(b) => (true, b),
        None => (false, s.strip_prefix('+').unwrap_or(s)),
    };
    let (int, frac) = match body.split_once(point) {
        Some((i, f)) => (i, Some(f)),
        None => (body, None),
    };
    let int = ungroup(int, grouping)?;
    let frac = frac.unwrap_or("");
    if (int.is_empty() && frac.is_empty()) || !frac.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (kept, extra) = frac.split_at(frac.len().min(scale as usize));
    if !extra.bytes().all(|b| b == b'0') {
        return None;
    }
    let digits = format!("{int}{kept:0<w$}", w = scale as usize);
    let digits = digits.trim_start_matches('0');
    if digits.len() > DECIMAL_PRECISION as usize {
        return None;
    }
    let v: i128 = if digits.is_empty() {
        0
    } else {
        digits.parse().ok()?
    };
    Some(if negative { -v } else { v })
}

/// The integer part's digits, its thousands marks checked and taken out.
fn ungroup(int: &str, grouping: Option<char>) -> Option<String> {
    let plain = |p: &str| p.bytes().all(|b| b.is_ascii_digit());
    match grouping {
        Some(g) if int.contains(g) => {
            let mut parts = int.split(g);
            let first = parts.next()?;
            let ok_first = (1..=3).contains(&first.len()) && plain(first);
            let rest: Vec<&str> = parts.collect();
            (ok_first && rest.iter().all(|p| p.len() == 3 && plain(p)))
                .then(|| std::iter::once(first).chain(rest).collect())
        }
        _ => plain(int).then(|| int.to_owned()),
    }
}

/// Days since 1970-01-01 of a real date written in `format` (years
/// 1000–9999).
pub fn date(s: &str, format: DateFormat) -> Option<i32> {
    let b = s.as_bytes();
    let num = |r: std::ops::Range<usize>| -> Option<i32> {
        let p = b.get(r)?;
        p.iter()
            .all(u8::is_ascii_digit)
            .then(|| p.iter().fold(0, |a, c| a * 10 + i32::from(c - b'0')))
    };
    let (y, m, d) = match format {
        DateFormat::Dmy if b.len() == 10 && b[2] == b'/' && b[5] == b'/' => {
            (num(6..10)?, num(3..5)?, num(0..2)?)
        }
        DateFormat::Iso if b.len() == 10 && b[4] == b'-' && b[7] == b'-' => {
            (num(0..4)?, num(5..7)?, num(8..10)?)
        }
        DateFormat::Compact if b.len() == 8 => (num(0..4)?, num(4..6)?, num(6..8)?),
        _ => return None,
    };
    if y < 1000 {
        return None;
    }
    days(y, m, d)
}

/// The least share of a column's non-empty sample values a type must
/// read for the column to take it: the few others become rejects when the
/// file is converted, not a reason to read the column as text.
pub const TYPE_SHARE: f64 = 0.9;

/// The most confidence a type has when some sample value does not read as
/// it (a person should look: the layout shows it below 80 %).
pub const MIXED_CONFIDENCE: u8 = 79;

/// The type of a column from its sample values, with how sure it is: of
/// date, integer and decimal, the one the most non-empty values parse as
/// when that is at least [`TYPE_SHARE`] of them (on a tie, in that order),
/// else text. A type some values do not fit is less sure: its share's
/// confidence lowered four times the share left out, at most
/// [`MIXED_CONFIDENCE`]. Integers with a leading zero are codes: text.
/// Pure.
pub fn kind(values: &[&str]) -> Item<ColumnType> {
    let vals: Vec<&str> = values
        .iter()
        .map(|v| v.trim())
        .filter(|v| !v.is_empty())
        .collect();
    if vals.is_empty() {
        return Item::detected(ColumnType::TEXT, 0);
    }
    let share = |ty: &ColumnType| {
        vals.iter().filter(|v| ty.parse(v).is_ok()).count() as f64 / vals.len() as f64
    };
    let mut candidates: Vec<ColumnType> = DateFormat::ALL
        .into_iter()
        .map(|format| ColumnType::Date { format })
        .collect();
    candidates.push(ColumnType::Integer);
    // The decimal's marks and scale from the values that look like numbers
    // (a bad value does not choose them).
    let numeric: Vec<&str> = vals
        .iter()
        .copied()
        .filter(|v| {
            v.bytes().any(|b| b.is_ascii_digit())
                && v.bytes()
                    .all(|b| b.is_ascii_digit() || b"+-.,".contains(&b))
        })
        .collect();
    for (point, grouping) in decimal_marks(&numeric) {
        let scale = numeric
            .iter()
            .filter_map(|v| v.rsplit_once(point).map(|(_, f)| f))
            .filter(|f| f.bytes().all(|b| b.is_ascii_digit()))
            .map(str::len)
            .max()
            .unwrap_or(0);
        candidates.push(ColumnType::Decimal {
            point,
            grouping,
            scale: scale.min(DECIMAL_PRECISION as usize) as u8,
        });
    }
    let mut best: Option<(ColumnType, f64)> = None;
    for ty in candidates {
        let s = share(&ty);
        if s >= TYPE_SHARE && best.as_ref().is_none_or(|(_, b)| s > *b) {
            best = Some((ty, s));
        }
    }
    let Some((ty, s)) = best else {
        return Item::detected(ColumnType::TEXT, 100);
    };
    let leading_zero = vals.iter().any(|v| {
        let d = v.strip_prefix('-').unwrap_or(v);
        d.len() > 1 && d.starts_with('0') && d.bytes().all(|b| b.is_ascii_digit())
    });
    if ty == ColumnType::Integer && leading_zero {
        return Item::detected(ColumnType::TEXT, 90);
    }
    Item::detected(ty, confidence(s, vals.len()))
}

/// How sure a type read by `share` of `n` non-empty values is: fewer
/// values, less sure (10 or more give the whole share); values it does not
/// read lower it four times their share, to at most [`MIXED_CONFIDENCE`].
#[must_use]
pub fn confidence(share: f64, n: usize) -> u8 {
    let sure = share * 100.0 * (n.min(10) as f64 / 10.0);
    if share >= 1.0 {
        return sure.round() as u8;
    }
    let lowered = sure * (1.0 - 4.0 * (1.0 - share)).max(0.0);
    (lowered.round() as u8).min(MIXED_CONFIDENCE)
}

/// The decimal marks to try: both marks seen → the one written last in a
/// value is the point, the other the grouping; else `,` then `.` alone.
fn decimal_marks(vals: &[&str]) -> Vec<(char, Option<char>)> {
    let both = vals.iter().find(|v| v.contains(',') && v.contains('.'));
    match both {
        Some(v) if v.rfind(',') > v.rfind('.') => vec![(',', Some('.'))],
        Some(_) => vec![('.', Some(','))],
        None => vec![(',', None), ('.', None)],
    }
}

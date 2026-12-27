//! Column types, their cells and their detection (decision 0114, point 7,
//! and the amendment of 2026-12-27, ruling 4): integer, decimal with `.` or
//! `,` (and a thousands mark; implied decimals, a trailing sign, a rate
//! written ×100), dates in the forms of [`DateFormat`] (several tried in
//! order; two-digit years under a declared pivot), text. Leading zeros keep
//! a code as text. An empty cell is null whatever the type.

use serde::{Deserialize, Serialize};

use crate::codes::RejectReason;
use crate::layout::Item;

/// How a date is written, by its `java.time.format.DateTimeFormatter`
/// pattern (Trino's `parse_datetime` syntax: `dd` day, `MM` month, `yyyy` /
/// `yy` year; amendment of 2026-12-27). The earlier names (`dmy`, `iso`,
/// `compact`…) are still read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DateFormat {
    /// The common form in Colombia.
    #[serde(rename = "dd/MM/yyyy", alias = "dmy")]
    Dmy,
    #[serde(rename = "yyyy-MM-dd", alias = "iso")]
    Iso,
    #[serde(rename = "yyyyMMdd", alias = "compact")]
    Compact,
    /// As regulators' planos write it.
    #[serde(rename = "ddMMyyyy", alias = "dmy_compact")]
    DmyCompact,
    #[serde(rename = "MM/dd/yyyy", alias = "mdy")]
    Mdy,
    /// The century from the column's pivot.
    #[serde(rename = "dd/MM/yy", alias = "dmy_short")]
    DmyShort,
    /// The century from the column's pivot.
    #[serde(rename = "ddMMyy", alias = "dmy_compact_short")]
    DmyCompactShort,
    /// The century from the column's pivot.
    #[serde(rename = "yyMMdd", alias = "compact_short")]
    CompactShort,
}

impl DateFormat {
    /// The forms detection tries (the others are declared by a person).
    pub const ALL: [Self; 3] = [Self::Dmy, Self::Iso, Self::Compact];

    /// Every form, for the texts and the editor.
    pub const EVERY: [Self; 8] = [
        Self::Dmy,
        Self::Iso,
        Self::Compact,
        Self::DmyCompact,
        Self::Mdy,
        Self::DmyShort,
        Self::DmyCompactShort,
        Self::CompactShort,
    ];

    /// Whether the form writes the year with two digits (a pivot needed).
    #[must_use]
    pub fn short_year(self) -> bool {
        matches!(
            self,
            Self::DmyShort | Self::DmyCompactShort | Self::CompactShort
        )
    }
}

fn no(b: &bool) -> bool {
    !*b
}

/// A column's type.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum ColumnType {
    /// A signed 64-bit integer.
    Integer,
    /// A decimal written with `point` (`.` or `,`), optionally grouped in
    /// thousands by `grouping`; `scale` digits after the point at most.
    /// `implied`: no point written, the last digits are the decimals;
    /// `trailing_sign`: a `-` or `+` may follow the digits; `percent`: the
    /// text is the value ×100 (a rate), so it holds two decimals fewer.
    Decimal {
        point: char,
        grouping: Option<char>,
        scale: u8,
        #[serde(default, skip_serializing_if = "no")]
        implied: bool,
        #[serde(default, skip_serializing_if = "no")]
        trailing_sign: bool,
        #[serde(default, skip_serializing_if = "no")]
        percent: bool,
    },
    /// A date in `format`, else in each of `also` in order; a two-digit
    /// year below `pivot` is 20yy, from it 19yy.
    Date {
        format: DateFormat,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        also: Vec<DateFormat>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pivot: Option<u8>,
    },
    /// Text, at most `max_chars` characters when bronze's type says so.
    Text { max_chars: Option<u32> },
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
        match self {
            Self::Integer => integer(cell)
                .map(Value::Integer)
                .ok_or(RejectReason::ValueNotInteger),
            Self::Decimal { scale, .. } => crate::numbers::read(self, cell)
                .map(|unscaled| Value::Decimal {
                    unscaled,
                    scale: *scale,
                })
                .ok_or(RejectReason::ValueNotDecimal),
            Self::Date {
                format,
                also,
                pivot,
            } => std::iter::once(format)
                .chain(also)
                .find_map(|f| crate::datefmt::read(cell, *f, *pivot))
                .map(Value::Date)
                .ok_or(RejectReason::ValueNotDate),
            Self::Text { .. } => unreachable!("handled above"),
        }
    }

    /// A decimal of the plain form, with no option set.
    #[must_use]
    pub const fn decimal(point: char, grouping: Option<char>, scale: u8) -> Self {
        Self::Decimal {
            point,
            grouping,
            scale,
            implied: false,
            trailing_sign: false,
            percent: false,
        }
    }

    /// A date in one form.
    #[must_use]
    pub const fn date(format: DateFormat) -> Self {
        Self::Date {
            format,
            also: Vec::new(),
            pivot: None,
        }
    }

    /// The type as fingerprints before 2026-12-27 wrote it (no new option
    /// set); with options, that text and the options after it, so a layout
    /// saved before reads under the same fingerprint.
    #[must_use]
    pub fn fingerprint_text(&self) -> String {
        match self {
            Self::Decimal {
                point,
                grouping,
                scale,
                implied,
                trailing_sign,
                percent,
            } => {
                let base = format!(
                    "Decimal {{ point: {point:?}, grouping: {grouping:?}, scale: {scale} }}"
                );
                if *implied || *trailing_sign || *percent {
                    format!("{base} +{implied},{trailing_sign},{percent}")
                } else {
                    base
                }
            }
            Self::Date {
                format,
                also,
                pivot,
            } => {
                let base = format!("Date {{ format: {format:?} }}");
                if also.is_empty() && pivot.is_none() {
                    base
                } else {
                    format!("{base} +{also:?},{pivot:?}")
                }
            }
            other => format!("{other:?}"),
        }
    }

    /// A value written as a file of this type writes it (no grouping);
    /// `parse(render(v)) == v` for every value of the type.
    pub fn render(&self, v: &Value) -> String {
        match (self, v) {
            (_, Value::Null) => String::new(),
            (_, Value::Integer(i)) => i.to_string(),
            (
                Self::Decimal {
                    point,
                    implied,
                    trailing_sign,
                    percent,
                    ..
                },
                Value::Decimal { unscaled, scale },
            ) => {
                if *implied || *trailing_sign || *percent {
                    return crate::numbers::render(self, *unscaled);
                }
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
            (Self::Date { format, .. }, Value::Date(d)) => crate::datefmt::render(*d, *format),
            (_, Value::Text(t)) => t.clone(),
            (_, other) => format!("{other:?}"),
        }
    }
}

/// A value as the platform shows it: an integer or decimal with `.`, a
/// date `yyyy-mm-dd`, text as it is, null empty.
#[must_use]
pub fn display(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::Integer(i) => i.to_string(),
        Value::Decimal { .. } => ColumnType::decimal('.', None, 0).render(v),
        Value::Date(d) => crate::datefmt::render(*d, DateFormat::Iso),
        Value::Text(t) => t.clone(),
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
pub(crate) fn decimal(s: &str, point: char, grouping: Option<char>, scale: u8) -> Option<i128> {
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
/// 1000–9999; a two-digit year's form reads none without a pivot).
pub fn date(s: &str, format: DateFormat) -> Option<i32> {
    crate::datefmt::read(s, format, None)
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
    let mut candidates: Vec<ColumnType> =
        DateFormat::ALL.into_iter().map(ColumnType::date).collect();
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
        candidates.push(ColumnType::decimal(
            point,
            grouping,
            scale.min(DECIMAL_PRECISION as usize) as u8,
        ));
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

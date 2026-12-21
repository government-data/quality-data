//! Which files a cut reads (decision 0114, point 10). A file's date comes
//! from its series' name pattern when it declares one (ruling 5), else from
//! its arrival in the platform's time zone; `snapshot`/`replace` read the
//! newest file dated on or before the cut, `incremental`/`upsert` every
//! file so dated whose content no earlier cut loaded. A file replaced under
//! its name (`replace=true`, ruling 4) is read again as a correction.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Datelike, NaiveDate, Utc};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};

/// A piece of a series' name pattern.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Piece {
    Literal(String),
    /// `*`: any run of characters, possibly none.
    Any,
    /// `{yyyy-mm-dd}`, `{yyyymmdd}`, `{yyyy-mm}` (the month's last day).
    Date(Token),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Token {
    IsoDay,
    CompactDay,
    Month,
}

impl Token {
    fn width(self) -> usize {
        match self {
            Self::IsoDay => 10,
            Self::CompactDay => 8,
            Self::Month => 7,
        }
    }

    fn read(self, s: &str) -> Option<NaiveDate> {
        let b = s.as_bytes();
        let digits = |r: std::ops::Range<usize>| {
            b[r.clone()]
                .iter()
                .all(u8::is_ascii_digit)
                .then(|| s[r].parse::<u32>().ok())
                .flatten()
        };
        match self {
            Self::IsoDay if b[4] == b'-' && b[7] == b'-' => {
                NaiveDate::from_ymd_opt(digits(0..4)? as i32, digits(5..7)?, digits(8..10)?)
            }
            Self::CompactDay => {
                NaiveDate::from_ymd_opt(digits(0..4)? as i32, digits(4..6)?, digits(6..8)?)
            }
            Self::Month if b[4] == b'-' => {
                let first = NaiveDate::from_ymd_opt(digits(0..4)? as i32, digits(5..7)?, 1)?;
                let next = first.checked_add_months(chrono::Months::new(1))?;
                next.pred_opt()
            }
            _ => None,
        }
    }
}

/// A series' name pattern: `ventas_{yyyy-mm-dd}.csv`, `clientes_*.txt`,
/// `maestro.csv`; at most one date token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamePattern {
    pieces: Vec<Piece>,
}

impl NamePattern {
    /// Parses a pattern; `None` for an unknown `{…}` token, an unclosed
    /// one, or two date tokens.
    pub fn parse(pattern: &str) -> Option<Self> {
        let mut pieces = Vec::new();
        let mut lit = String::new();
        let mut rest = pattern;
        while let Some(c) = rest.chars().next() {
            let flush = |lit: &mut String, pieces: &mut Vec<Piece>| {
                if !lit.is_empty() {
                    pieces.push(Piece::Literal(std::mem::take(lit)));
                }
            };
            if c == '*' {
                flush(&mut lit, &mut pieces);
                pieces.push(Piece::Any);
                rest = &rest[1..];
            } else if c == '{' {
                let end = rest.find('}')?;
                let token = match &rest[1..end] {
                    "yyyy-mm-dd" => Token::IsoDay,
                    "yyyymmdd" => Token::CompactDay,
                    "yyyy-mm" => Token::Month,
                    _ => return None,
                };
                flush(&mut lit, &mut pieces);
                pieces.push(Piece::Date(token));
                rest = &rest[end + 1..];
            } else {
                lit.push(c);
                rest = &rest[c.len_utf8()..];
            }
        }
        if !lit.is_empty() {
            pieces.push(Piece::Literal(lit));
        }
        let dates = pieces
            .iter()
            .filter(|p| matches!(p, Piece::Date(_)))
            .count();
        (dates <= 1).then_some(Self { pieces })
    }

    /// Whether the pattern has a date token.
    pub fn dated(&self) -> bool {
        self.pieces.iter().any(|p| matches!(p, Piece::Date(_)))
    }

    /// Whether `name` belongs to the series, and the date its name says.
    pub fn read(&self, name: &str) -> Option<Option<NaiveDate>> {
        matches(&self.pieces, name)
    }

    /// The name of the series' file of `date` (each `*` left empty).
    pub fn name_for(&self, date: NaiveDate) -> String {
        self.pieces
            .iter()
            .map(|p| match p {
                Piece::Literal(l) => l.clone(),
                Piece::Any => String::new(),
                Piece::Date(Token::IsoDay) => date.format("%Y-%m-%d").to_string(),
                Piece::Date(Token::CompactDay) => date.format("%Y%m%d").to_string(),
                Piece::Date(Token::Month) => format!("{:04}-{:02}", date.year(), date.month()),
            })
            .collect()
    }
}

fn matches(pieces: &[Piece], name: &str) -> Option<Option<NaiveDate>> {
    let Some((first, rest)) = pieces.split_first() else {
        return name.is_empty().then_some(None);
    };
    match first {
        Piece::Literal(l) => matches(rest, name.strip_prefix(l.as_str())?),
        Piece::Date(t) => {
            let head = name.get(..t.width())?;
            let date = t.read(head)?;
            matches(rest, &name[t.width()..]).map(|d| d.or(Some(date)))
        }
        Piece::Any => name
            .char_indices()
            .map(|(i, _)| i)
            .chain(std::iter::once(name.len()))
            .find_map(|i| matches(rest, &name[i..])),
    }
}

/// The date a file's name says under its series' pattern; `None` without
/// a pattern, without a date token, or when the name is not of the series.
pub fn file_date(pattern: Option<&NamePattern>, name: &str) -> Option<NaiveDate> {
    pattern?.read(name)?
}

/// A file's date: [`file_date`], else the day it arrived in the
/// platform's time zone (ruling 5).
pub fn dated(
    pattern: Option<&NamePattern>,
    name: &str,
    arrived: DateTime<Utc>,
    tz: Tz,
) -> NaiveDate {
    file_date(pattern, name).unwrap_or_else(|| arrived.with_timezone(&tz).date_naive())
}

/// A cut's load strategy, as `from.load.strategy` says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoadStrategy {
    Snapshot,
    Replace,
    Incremental,
    Upsert,
    Cdc,
}

/// A file of the series as it stands: its current content and date.
/// `seq` orders arrivals (a later landing, a larger number).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Arrived {
    pub name: String,
    pub sha256: String,
    pub date: NaiveDate,
    pub seq: u64,
}

/// A file content an accepted load of a cut read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Loaded {
    pub name: String,
    pub sha256: String,
    pub cut: NaiveDate,
}

/// A file a cut reads; `correction`: its name was loaded before with
/// other content (its earlier rows are retired by `_file`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Picked {
    pub name: String,
    pub sha256: String,
    pub correction: bool,
}

/// The files a cut reads, and the names skipped because the same content
/// was already loaded or picked under another name (an INFO line each).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pick {
    pub files: Vec<Picked>,
    pub same_content: Vec<String>,
}

/// `cdc` has no meaning for files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CdcNotSupported;

impl CdcNotSupported {
    pub fn code(self) -> &'static str {
        "cdc_not_supported"
    }
}

/// The files the cut of `cut` reads. `files`: the series' files (several
/// entries of one name: the latest `seq` is the file); `loaded`: what
/// accepted loads read (only those of cuts before `cut` count, so running
/// a cut again picks the same); `from`: the window's first day, if any.
/// An empty pick means nothing arrived (`file_not_arrived` once waited).
pub fn files_for_cut(
    strategy: LoadStrategy,
    files: &[Arrived],
    loaded: &[Loaded],
    cut: NaiveDate,
    from: Option<NaiveDate>,
) -> Result<Pick, CdcNotSupported> {
    let mut current: BTreeMap<&str, &Arrived> = BTreeMap::new();
    for f in files {
        let e = current.entry(&f.name).or_insert(f);
        if f.seq > e.seq {
            *e = f;
        }
    }
    let mut due: Vec<&Arrived> = current
        .into_values()
        .filter(|f| f.date <= cut && from.is_none_or(|d| f.date >= d))
        .collect();
    due.sort_by(|a, b| (a.date, a.seq, &a.name).cmp(&(b.date, b.seq, &b.name)));
    let earlier: Vec<&Loaded> = loaded.iter().filter(|l| l.cut < cut).collect();
    let corrected = |f: &Arrived| {
        earlier
            .iter()
            .any(|l| l.name == f.name && l.sha256 != f.sha256)
    };
    let picked = |f: &Arrived| Picked {
        name: f.name.clone(),
        sha256: f.sha256.clone(),
        correction: corrected(f),
    };
    let mut pick = Pick::default();
    match strategy {
        LoadStrategy::Cdc => return Err(CdcNotSupported),
        LoadStrategy::Snapshot | LoadStrategy::Replace => {
            pick.files.extend(due.last().map(|f| picked(f)))
        }
        LoadStrategy::Incremental | LoadStrategy::Upsert => {
            let mut seen: BTreeSet<&str> = earlier.iter().map(|l| l.sha256.as_str()).collect();
            for f in due {
                let loaded_as_is = earlier
                    .iter()
                    .any(|l| l.name == f.name && l.sha256 == f.sha256);
                if loaded_as_is {
                    continue;
                }
                if seen.insert(&f.sha256) {
                    pick.files.push(picked(f));
                } else {
                    pick.same_content.push(f.name.clone());
                }
            }
        }
    }
    Ok(pick)
}

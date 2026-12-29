//! Which files a cut loads and which loaded rows it reads (decision 0114,
//! point 10, as the user ruled it on 2026-12-21: "pasa todo el tiempo, no
//! guardan relación las filas con la fecha del archivo, la metadata del
//! archivo es auditoría").
//!
//! A file's name, the date its name says ([`file_date`], [`dated`]), when
//! it landed and its rows' `_file`/`_line`/`_offset` are provenance: shown,
//! never what a cut reads. Only the landed order (`seq`) and each name's
//! content (`sha256`) decide; a file is its name, so content another name
//! holds too never makes a file a duplicate:
//!
//! - `snapshot` / `replace`: the newest file landed is the whole table;
//! - `incremental` / `upsert`: every file not loaded yet, whole, whatever
//!   dates its rows carry (a late file too); a reload loads every landed
//!   file again ([`reload_due`]);
//! - a cut reads every loaded file's rows, each name's newest loaded
//!   content from the newest load that holds it ([`files_read`]): a file
//!   landed again under its name (`replace=true`, ruling 4) retires its
//!   earlier content's rows once its new content is loaded;
//! - with a key, each key's rows come from the file landed last that holds
//!   it (the read's `order`); without one, the rows add up.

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
    /// `{…}`: a date written by pattern letters (`{yyyyMMdd}`).
    Date(Token),
}

/// One element of a date token: a run of a pattern letter, or a literal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    /// `y` × width (1–4): 4 the whole year, fewer a reduced year.
    Year(usize),
    /// `MM`.
    Month,
    /// `dd`.
    Day,
    /// `-`, `_` or `.` between them.
    Sep(char),
}

/// A date token by `java.time.format.DateTimeFormatter` pattern letters
/// (`yyyyMMdd`, `yyyy-MM-dd`, `yyMMdd`, `yMMdd`, `ddMMyyyy`, `yyyy-MM`):
/// a year, a month and maybe a day, each once, `-`, `_`, `.` between them.
/// Without a day the month's last day. A year of fewer than four digits is
/// a reduced value, as `DateTimeFormatterBuilder::appendValueReduced`
/// reads one: the year in `base .. base + 10^width` ending in those
/// digits (`yy`: base 2000 unless one is given; `y` and `yyy` need one).
/// The first names, `{yyyymmdd}`, `{yyyy-mm-dd}` and `{yyyy-mm}`, still
/// read as `{yyyyMMdd}`, `{yyyy-MM-dd}` and `{yyyy-MM}`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Token {
    parts: Vec<Part>,
    base: i32,
}

/// The base of `yy` when none is given, as `DateTimeFormatter`'s.
const BASE_YY: i32 = 2000;

impl Token {
    fn parse(text: &str, base: Option<i32>) -> Option<Self> {
        let text = match text {
            "yyyymmdd" => "yyyyMMdd",
            "yyyy-mm-dd" => "yyyy-MM-dd",
            "yyyy-mm" => "yyyy-MM",
            t => t,
        };
        let mut parts = Vec::new();
        let chars: Vec<char> = text.chars().collect();
        let mut i = 0;
        while i < chars.len() {
            let c = chars[i];
            let run = chars[i..].iter().take_while(|x| **x == c).count();
            let part = match (c, run) {
                ('y', 1..=4) => Part::Year(run),
                ('M', 2) => Part::Month,
                ('d', 2) => Part::Day,
                ('-' | '_' | '.', 1) => Part::Sep(c),
                _ => return None,
            };
            if !matches!(part, Part::Sep(_))
                && parts
                    .iter()
                    .any(|p| std::mem::discriminant(p) == std::mem::discriminant(&part))
            {
                return None;
            }
            parts.push(part);
            i += run;
        }
        let year = parts.iter().find_map(|p| match p {
            Part::Year(w) => Some(*w),
            _ => None,
        })?;
        if !parts.contains(&Part::Month) {
            return None;
        }
        let base = match (year, base) {
            (4, _) => 0,
            (_, Some(b)) if (1000..=9999).contains(&b) => b,
            (2, None) => BASE_YY,
            _ => return None,
        };
        Some(Self { parts, base })
    }

    fn width(&self) -> usize {
        self.parts
            .iter()
            .map(|p| match p {
                Part::Year(w) => *w,
                Part::Month | Part::Day => 2,
                Part::Sep(_) => 1,
            })
            .sum()
    }

    fn read(&self, s: &str) -> Option<NaiveDate> {
        let b = s.as_bytes();
        let (mut y, mut m, mut d) = (None, None, None);
        let mut at = 0;
        for p in &self.parts {
            let w = match p {
                Part::Year(w) => *w,
                Part::Month | Part::Day => 2,
                Part::Sep(c) => {
                    if b.get(at) != Some(&(*c as u8)) {
                        return None;
                    }
                    at += 1;
                    continue;
                }
            };
            let digits = b.get(at..at + w)?;
            if !digits.iter().all(u8::is_ascii_digit) {
                return None;
            }
            let v = digits
                .iter()
                .fold(0i32, |a, c| a * 10 + i32::from(c - b'0'));
            match p {
                Part::Year(w) => y = Some(reduced_year(v, *w, self.base)),
                Part::Month => m = Some(v),
                _ => d = Some(v),
            }
            at += w;
        }
        let (y, m) = (y?, u32::try_from(m?).ok()?);
        match d {
            Some(d) => NaiveDate::from_ymd_opt(y, m, u32::try_from(d).ok()?),
            None => {
                let first = NaiveDate::from_ymd_opt(y, m, 1)?;
                first.checked_add_months(chrono::Months::new(1))?.pred_opt()
            }
        }
    }

    fn render(&self, date: NaiveDate) -> String {
        self.parts
            .iter()
            .map(|p| match p {
                Part::Year(4) => format!("{:04}", date.year()),
                Part::Year(w) => {
                    let m = 10i32.pow(*w as u32);
                    format!("{:0w$}", date.year().rem_euclid(m), w = *w)
                }
                Part::Month => format!("{:02}", date.month()),
                Part::Day => format!("{:02}", date.day()),
                Part::Sep(c) => c.to_string(),
            })
            .collect()
    }
}

/// The year in `base .. base + 10^width` whose last `width` digits are `v`
/// (a whole year when `width` is 4).
#[must_use]
pub fn reduced_year(v: i32, width: usize, base: i32) -> i32 {
    if width >= 4 {
        return v;
    }
    let m = 10i32.pow(width as u32);
    let y = base - base.rem_euclid(m) + v;
    if y < base {
        y + m
    } else {
        y
    }
}

/// A series' name pattern: `ventas_{yyyy-MM-dd}.csv`, `clientes_*.txt`,
/// `maestro.csv`, `EP205{yMMdd}` (with a base year); at most one date
/// token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamePattern {
    pieces: Vec<Piece>,
}

impl NamePattern {
    /// Parses a pattern; `None` for an unknown `{…}` token, an unclosed
    /// one, two date tokens, or a reduced year of one or three digits.
    pub fn parse(pattern: &str) -> Option<Self> {
        Self::parse_based(pattern, None)
    }

    /// Parses a pattern whose reduced year (`{yMMdd}`, `{yyMMdd}`) reads
    /// from `base_year` on (1000–9999); `None` as [`Self::parse`].
    pub fn parse_based(pattern: &str, base_year: Option<i32>) -> Option<Self> {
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
                let token = Token::parse(&rest[1..end], base_year)?;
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
                Piece::Date(t) => t.render(date),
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

impl LoadStrategy {
    /// Whether a cut reads its loads together ([`files_read`]) rather
    /// than its own load alone.
    #[must_use]
    pub fn across(self) -> bool {
        matches!(self, Self::Incremental | Self::Upsert)
    }
}

/// How often an incremental load reads every file again
/// (`from.load.reload.every`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reload {
    Weekly,
    Monthly,
}

/// A file of the series as it stands: its content and its place in the
/// landed order (`seq`: a later landing, a larger number). Several entries
/// of one name: the one landed last is the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Arrived {
    pub name: String,
    pub sha256: String,
    pub seq: u64,
}

/// A file content the accepted load `load` of `cut` holds; `seq`: where
/// that content was landed in order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Loaded {
    pub name: String,
    pub sha256: String,
    pub cut: NaiveDate,
    pub load: String,
    pub seq: u64,
}

/// A file a cut loads; `correction`: its name was loaded before with
/// other content (its earlier rows are retired once this one is loaded).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Picked {
    pub name: String,
    pub sha256: String,
    pub seq: u64,
    pub correction: bool,
}

/// The files a cut loads, in landed order. A file is its name: content
/// another name holds too is loaded under each name (decision 0114,
/// ruling 11: a replaced file retires its own rows and loads its new
/// content, whatever other file holds the same).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pick {
    pub files: Vec<Picked>,
}

/// `cdc` has no meaning for files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CdcNotSupported;

impl CdcNotSupported {
    pub fn code(self) -> &'static str {
        "cdc_not_supported"
    }
}

/// Each name's file now: the entry landed last.
fn current(files: &[Arrived]) -> Vec<&Arrived> {
    let mut by_name: BTreeMap<&str, &Arrived> = BTreeMap::new();
    for f in files {
        let e = by_name.entry(&f.name).or_insert(f);
        if f.seq > e.seq {
            *e = f;
        }
    }
    let mut out: Vec<&Arrived> = by_name.into_values().collect();
    out.sort_by(|a, b| (a.seq, &a.name).cmp(&(b.seq, &b.name)));
    out
}

/// Whether the cut of `cut` reloads every file: it has loads before it
/// and none of them in its period (`every`), as a database's reload is
/// the first cut of a week or a month.
#[must_use]
pub fn reload_due(cut: NaiveDate, every: Option<Reload>, loaded: &[Loaded]) -> bool {
    let Some(every) = every else {
        return false;
    };
    let mut earlier = loaded.iter().filter(|l| l.cut < cut).peekable();
    if earlier.peek().is_none() {
        return false;
    }
    let same = |d: NaiveDate| match every {
        Reload::Weekly => d.iso_week() == cut.iso_week(),
        Reload::Monthly => (d.year(), d.month()) == (cut.year(), cut.month()),
    };
    !earlier.any(|l| same(l.cut))
}

/// The files the cut of `cut` loads. `files`: the series' files as
/// landed; `loaded`: what accepted loads hold (only those of cuts before
/// `cut` count, so running a cut again picks the same and more only if
/// more landed); `reload`: [`reload_due`]. No date decides: a file's name
/// and when it landed are provenance. An empty pick: nothing landed
/// (`snapshot`, `replace`; `file_not_arrived`) or nothing new.
pub fn files_for_cut(
    strategy: LoadStrategy,
    files: &[Arrived],
    loaded: &[Loaded],
    cut: NaiveDate,
    reload: bool,
) -> Result<Pick, CdcNotSupported> {
    let now = current(files);
    let earlier: Vec<&Loaded> = loaded.iter().filter(|l| l.cut < cut).collect();
    let corrected = |f: &Arrived| {
        earlier
            .iter()
            .any(|l| l.name == f.name && l.sha256 != f.sha256)
    };
    let picked = |f: &Arrived| Picked {
        name: f.name.clone(),
        sha256: f.sha256.clone(),
        seq: f.seq,
        correction: corrected(f),
    };
    let mut pick = Pick::default();
    match strategy {
        LoadStrategy::Cdc => return Err(CdcNotSupported),
        LoadStrategy::Snapshot | LoadStrategy::Replace => {
            pick.files.extend(now.last().map(|f| picked(f)))
        }
        LoadStrategy::Incremental | LoadStrategy::Upsert => {
            // A file is its name: content another name holds is still this
            // name's file, loaded under it (its rows' `_file` names it).
            // Each name as loaded last: a name landed again with content it
            // had before (A, B, then A again) is loaded again, as B's rows
            // are the ones read until then.
            let mut last: BTreeMap<&str, &Loaded> = BTreeMap::new();
            for l in &earlier {
                let e = last.entry(&l.name).or_insert(l);
                if (l.cut, l.seq, &l.load) > (e.cut, e.seq, &e.load) {
                    *e = l;
                }
            }
            for f in now {
                let loaded_as_is = last
                    .get(f.name.as_str())
                    .is_some_and(|l| l.sha256 == f.sha256);
                if reload || !loaded_as_is {
                    pick.files.push(picked(f));
                }
            }
        }
    }
    Ok(pick)
}

/// A pick without the files that can no longer be read (decision 0114,
/// amendment of 2026-12-22): a file gone from its bucket (a lifecycle
/// expired it) and never converted. Gone is not a correction: rows loaded
/// before stay and are read as before. `incremental` / `upsert` leave such
/// a file out (nothing of it to load; on a reload its earlier load is
/// still the newest of its name); `snapshot` / `replace` keep it, so the
/// cut fails `file_gone` rather than read an older file as the table. The
/// files left out are given back, for the run's log. Pure.
pub fn readable_only(
    strategy: LoadStrategy,
    pick: Pick,
    unreadable: impl Fn(&Picked) -> bool,
) -> (Pick, Vec<Picked>) {
    if !strategy.across() {
        return (pick, Vec::new());
    }
    let (left, kept): (Vec<Picked>, Vec<Picked>) =
        pick.files.into_iter().partition(|p| unreadable(p));
    (Pick { files: kept }, left)
}

/// The value of a row's `_file`: its content and the name it came under.
#[must_use]
pub fn file_value(sha256: &str, name: &str) -> String {
    format!("{sha256}/{name}")
}

/// One loaded file's rows a cut reads: from the load `load` of `cut`, the
/// rows whose `_file` is `file`; `order`: its landed order, by which the
/// file landed last wins a key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileRead {
    pub cut: NaiveDate,
    pub load: String,
    pub name: String,
    pub file: String,
    pub order: u64,
}

/// The loaded rows the cut of `cut` reads, in landed order: for each name
/// loaded by a cut up to `cut` (included), its content loaded last (by
/// cut, then landed order) from that load. A replaced content's rows are
/// left out once its new content is loaded; a file loaded again (a
/// reload) is read from the newest load only. Pure.
#[must_use]
pub fn files_read(cut: NaiveDate, loaded: &[Loaded]) -> Vec<FileRead> {
    let mut newest: BTreeMap<&str, &Loaded> = BTreeMap::new();
    for l in loaded.iter().filter(|l| l.cut <= cut) {
        let e = newest.entry(&l.name).or_insert(l);
        if (l.cut, l.seq, &l.load) > (e.cut, e.seq, &e.load) {
            *e = l;
        }
    }
    let mut out: Vec<FileRead> = newest
        .into_values()
        .map(|l| FileRead {
            cut: l.cut,
            load: l.load.clone(),
            name: l.name.clone(),
            file: file_value(&l.sha256, &l.name),
            order: l.seq,
        })
        .collect();
    out.sort_by(|a, b| (a.order, &a.name).cmp(&(b.order, &b.name)));
    out
}

/// The loads `files_read(cut, loaded)` takes rows from: an accepted load
/// of an earlier cut not among them holds nothing the cut reads (what
/// `maintain` retires).
#[must_use]
pub fn loads_read(reads: &[FileRead]) -> BTreeSet<(NaiveDate, String)> {
    reads.iter().map(|r| (r.cut, r.load.clone())).collect()
}

/// Each key's rows as a keyed cut reads them, for checks against the SQL
/// that does it: of `rows` (`(file, key)`, a file by its `_file`), the
/// rows of the files `reads` reads, each key's from the file read with
/// the highest `order`. Without a key every read row stays.
#[must_use]
pub fn rows_read<'a, K: Ord + Clone>(
    reads: &[FileRead],
    rows: &'a [(String, K)],
    keyed: bool,
) -> Vec<&'a (String, K)> {
    let order: BTreeMap<&str, u64> = reads.iter().map(|r| (r.file.as_str(), r.order)).collect();
    let kept: Vec<&(String, K)> = rows
        .iter()
        .filter(|(f, _)| order.contains_key(f.as_str()))
        .collect();
    if !keyed {
        return kept;
    }
    let mut best: BTreeMap<&K, u64> = BTreeMap::new();
    for (f, k) in &kept {
        let o = order[f.as_str()];
        let e = best.entry(k).or_insert(o);
        *e = (*e).max(o);
    }
    kept.into_iter()
        .filter(|(f, k)| order[f.as_str()] == best[k])
        .collect()
}

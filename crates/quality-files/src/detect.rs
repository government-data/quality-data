//! Detection (decision 0114, point 7): a guess over a file's first bytes
//! that a person confirms. Encoding, separator among `; , \t | ^` with the
//! most consistent field count, the quote `"`, a header row, the columns'
//! names (or `col_N`) and types, each with a confidence.

use std::collections::{BTreeMap, BTreeSet};

use crate::codes::LayoutCode;
use crate::encoding::{encoding, sample_text, Encoding};
use crate::layout::{Column, Format, Item, Layout};
use crate::split::records;
use crate::types::{kind, ColumnType};

/// The separators tried, in this order on a tie.
pub const SEPARATORS: [char; 5] = [';', ',', '\t', '|', '^'];

/// The quote a delimited file is read with.
pub const QUOTE: char = '"';

/// How many records of a sample are read.
pub const SAMPLE_RECORDS: usize = 2000;

/// How much of a file is sampled (256 KiB).
pub const SAMPLE_BYTES: usize = 256 * 1024;

/// What a person already said about a file, for [`detect_with`]: each
/// item set is taken as said (confidence 100) and the rest guessed around
/// it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Hints {
    pub encoding: Option<Encoding>,
    /// `Some(None)`: one field per line.
    pub separator: Option<Option<char>>,
    pub header: Option<bool>,
}

/// A layout guessed from a file's first bytes (up to [`SAMPLE_BYTES`]; a
/// record cut at the sample's end is left out). Refused
/// `file_unreadable` when the bytes are not text: a NUL in a one-byte
/// encoding, or nothing but whitespace.
pub fn detect(sample: &[u8]) -> Result<Layout, LayoutCode> {
    detect_with(sample, Hints::default())
}

/// [`detect`], with the items a person set taken as said: switching the
/// header on names the columns from the first record and types them from
/// the records below it; off, they are `col_N` and the first record is data.
pub fn detect_with(sample: &[u8], hints: Hints) -> Result<Layout, LayoutCode> {
    let enc = match hints.encoding {
        Some(e) => Item::detected(e, 100),
        None => encoding(sample),
    };
    let text = sample_text(sample, enc.value).ok_or(LayoutCode::FileUnreadable)?;
    if text.contains('\0') || text.trim().is_empty() {
        return Err(LayoutCode::FileUnreadable);
    }
    let (separator, rows) = match hints.separator {
        Some(sep) => (Item::detected(sep, 100), sample_records(&text, sep)),
        None => shape(&text),
    };
    let header = match hints.header {
        Some(h) => Item::detected(h, 100),
        None => header(&rows),
    };
    let ncol = rows.iter().map(Vec::len).max().unwrap_or(0);
    let body = if header.value && !rows.is_empty() {
        &rows[1..]
    } else {
        &rows[..]
    };
    let names = names(if header.value { rows.first() } else { None }, ncol);
    let columns = names
        .into_iter()
        .enumerate()
        .map(|(c, name)| {
            let vals: Vec<&str> = body
                .iter()
                .filter_map(|r| r.get(c))
                .map(String::as_str)
                .collect();
            Column {
                name,
                ty: kind(&vals),
            }
        })
        .collect();
    let quoted = rows.is_empty() || text.contains(QUOTE);
    Ok(Layout {
        format: Format::Delimited {
            separator,
            quote: Item::detected(Some(QUOTE), if quoted { 100 } else { 90 }),
        },
        encoding: enc,
        header,
        columns,
    })
}

/// Whether a sample read with no separator looks like fixed-width text
/// (decision 0114, Phase 2): at least two lines, nine in ten of the same
/// length of 20 characters or more, half of them with a run of two spaces
/// (fields padded to their width). A list of codes, one per line, is not.
pub fn looks_fixed_width(sample: &[u8]) -> bool {
    let Some(text) = sample_text(sample, encoding(sample).value) else {
        return false;
    };
    let mut lines: Vec<&str> = text
        .lines()
        .map(|l| l.trim_end_matches('\r'))
        .filter(|l| !l.trim().is_empty())
        .collect();
    if !text.ends_with('\n') && lines.len() > 1 {
        lines.pop();
    }
    if lines.len() < 2 {
        return false;
    }
    let mut widths: BTreeMap<usize, usize> = BTreeMap::new();
    for l in &lines {
        *widths.entry(l.chars().count()).or_default() += 1;
    }
    let (width, hits) = widths
        .iter()
        .max_by_key(|(w, h)| (**h, **w))
        .map_or((0, 0), |(w, h)| (*w, *h));
    let padded = lines.iter().filter(|l| l.trim().contains("  ")).count();
    width >= 20 && hits * 10 >= lines.len() * 9 && padded * 2 >= lines.len()
}

/// The records a sample holds: the last one left out when the sample ends
/// in the middle of it (no final newline) and others came before.
pub(crate) fn sample_records(text: &str, sep: Option<char>) -> Vec<Vec<String>> {
    let mut rows = records(text, sep, Some(QUOTE), SAMPLE_RECORDS + 1);
    if rows.len() > SAMPLE_RECORDS || (!text.ends_with('\n') && rows.len() > 1) {
        rows.pop();
    }
    rows.retain(|r| !(r.len() == 1 && r[0].is_empty()));
    rows
}

/// The separator whose most common field count (> 1) covers the largest
/// share of records (at least 90 %). On a tie a `,` that only ever sits
/// between two digits is a decimal comma and loses (a `;` file of decimal
/// commas splits as evenly by `,`), then the order of [`SEPARATORS`]
/// decides. None: one field per line, at 50 %.
fn shape(text: &str) -> (Item<Option<char>>, Vec<Vec<String>>) {
    let mut best: Option<(Rank, char, Vec<Vec<String>>)> = None;
    for (order, sep) in SEPARATORS.into_iter().enumerate() {
        let rows = sample_records(text, Some(sep));
        let mut counts: BTreeMap<usize, usize> = BTreeMap::new();
        for r in &rows {
            *counts.entry(r.len()).or_default() += 1;
        }
        let Some((n, hits)) = counts
            .iter()
            .max_by_key(|(n, h)| (**h, **n))
            .map(|(n, h)| (*n, *h))
        else {
            continue;
        };
        let share = hits as f64 / rows.len() as f64;
        let rank = (
            share,
            !(sep == ',' && decimal_commas(text)),
            usize::MAX - order,
        );
        let better = best
            .as_ref()
            .is_none_or(|(r, _, _)| rank.partial_cmp(r) == Some(std::cmp::Ordering::Greater));
        if n >= 2 && share >= 0.9 && better {
            best = Some((rank, sep, rows));
        }
    }
    match best {
        Some(((share, _, _), sep, rows)) => (
            Item::detected(Some(sep), (share * 100.0).round() as u8),
            rows,
        ),
        None => (Item::detected(None, 50), sample_records(text, None)),
    }
}

/// (share, not a decimal mark, earlier in the list) ranks a separator.
type Rank = (f64, bool, usize);

/// Whether every `,` of the text has a digit on each side.
fn decimal_commas(text: &str) -> bool {
    let b = text.as_bytes();
    let mut any = false;
    for (i, c) in b.iter().enumerate() {
        if *c == b',' {
            any = true;
            let digit = |j: Option<usize>| j.and_then(|j| b.get(j)).is_some_and(u8::is_ascii_digit);
            if !digit(i.checked_sub(1)) || !digit(Some(i + 1)) {
                return false;
            }
        }
    }
    any
}

/// A header when the first record's values are distinct, non-empty text
/// and either some column is typed below it, or every value looks like a
/// name (short, no space) while some value below does not. A lone record
/// of such values is a header with nothing below it (60 %).
pub fn header(rows: &[Vec<String>]) -> Item<bool> {
    let Some((first, rest)) = rows.split_first() else {
        return Item::detected(false, 0);
    };
    let distinct: BTreeSet<&str> = first.iter().map(|v| v.trim()).collect();
    let names_like = distinct.len() == first.len() && first.iter().all(|v| !v.trim().is_empty());
    let typed = first
        .iter()
        .any(|v| kind(&[v.as_str()]).value != ColumnType::TEXT);
    if rest.is_empty() {
        // A lone record (the first file of a series may hold only its
        // header): names when they look like names, else one row of data.
        return Item::detected(names_like && !typed, 60);
    }
    if !names_like || typed {
        return Item::detected(false, 90);
    }
    let typed_below = (0..first.len()).any(|c| {
        let vals: Vec<&str> = rest
            .iter()
            .filter_map(|r| r.get(c))
            .map(String::as_str)
            .collect();
        kind(&vals).value != ColumnType::TEXT
    });
    if typed_below {
        return Item::detected(true, 95);
    }
    let short = |v: &str| v.chars().count() <= 30 && !v.trim().contains(' ');
    let first_short = first.iter().all(|v| short(v));
    let below_long = rest.iter().flatten().any(|v| !short(v));
    Item::detected(first_short && below_long, 60)
}

/// The columns' names: the header's, trimmed, `col_N` for an empty one and
/// a `_2`, `_3`… for a repeated one; without a header `col_1`…
pub(crate) fn names(header: Option<&Vec<String>>, ncol: usize) -> Vec<String> {
    let mut seen = BTreeSet::new();
    (0..ncol)
        .map(|c| {
            let raw = header
                .and_then(|h| h.get(c))
                .map(|v| v.trim())
                .unwrap_or("");
            let base = if raw.is_empty() {
                format!("col_{}", c + 1)
            } else {
                raw.to_owned()
            };
            let mut name = base.clone();
            let mut k = 2;
            while !seen.insert(name.clone()) {
                name = format!("{base}_{k}");
                k += 1;
            }
            name
        })
        .collect()
}

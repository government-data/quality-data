//! A first guess of a fixed-width file's layout (decision 0114, amendment
//! of 2026-12-27, ruling 1): its encoding, how its lines end, the detail
//! lines' width as one column `col_1`, and a header or trailer record when
//! the first or last line is of another width. A person then cuts the
//! fields by position in the layout dialog; nothing here is a guess of
//! the fields themselves.

use std::collections::BTreeMap;

use crate::codes::LayoutCode;
use crate::encoding::{encoding, sample_text, Encoding};
use crate::layout::{Column, Format, Item, Layout};
use crate::records_fixed::{Line, LineEnd, Record, Role, When};
use crate::types::ColumnType;

fn text_column(name: &str, start: u32, end: u32) -> Column {
    let mut c = Column::new(
        name,
        Item::detected(ColumnType::Text { max_chars: None }, 50),
    );
    c.start = Some(start);
    c.end = Some(end);
    c
}

/// The sample's lines (a last one cut by the sample's end left out) and
/// whether every line ends in `\r\n`.
fn lines(text: &str) -> (Vec<&str>, bool) {
    let mut all: Vec<&str> = text.split_inclusive('\n').collect();
    if !text.ends_with('\n') && all.len() > 1 {
        all.pop();
    }
    let crlf = !all.is_empty()
        && all
            .iter()
            .all(|l| !l.ends_with('\n') || l.ends_with("\r\n"));
    let out = all
        .into_iter()
        .map(|l| l.trim_end_matches('\n').trim_end_matches('\r'))
        .filter(|l| !l.trim().is_empty())
        .collect();
    (out, crlf)
}

fn width(l: &str) -> u32 {
    u32::try_from(l.chars().count()).unwrap_or(u32::MAX)
}

/// The layout guessed: `file_unreadable` when the sample is not text.
pub fn detect_fixed(sample: &[u8], enc: Option<Encoding>) -> Result<Layout, LayoutCode> {
    let enc = enc.map_or_else(|| encoding(sample), |e| Item::detected(e, 100));
    let text = sample_text(sample, enc.value).ok_or(LayoutCode::FileUnreadable)?;
    if text.contains('\0') || text.trim().is_empty() {
        return Err(LayoutCode::FileUnreadable);
    }
    let (lines, crlf) = lines(&text);
    let mut widths: BTreeMap<u32, usize> = BTreeMap::new();
    for l in &lines {
        *widths.entry(width(l)).or_default() += 1;
    }
    let detail = widths
        .iter()
        .max_by_key(|(w, n)| (**n, **w))
        .map_or(1, |(w, _)| (*w).max(1));
    let mut records = Vec::new();
    let first = lines.first().map(|l| width(l));
    let last = (lines.len() > 2)
        .then(|| lines.last().map(|l| width(l)))
        .flatten();
    for (name, role, line, w) in [
        ("encabezado", Role::Header, Line::First, first),
        ("pie", Role::Trailer, Line::Last, last),
    ] {
        if let Some(w) = w.filter(|w| *w != detail && *w > 0) {
            records.push(Record {
                name: name.into(),
                role,
                when: Some(When::Line(line)),
                fields: vec![text_column("campo_1", 1, w)],
                width: Some(w),
            });
        }
    }
    if !records.is_empty() {
        records.push(Record {
            name: "detalle".into(),
            role: Role::Detail,
            when: None,
            fields: Vec::new(),
            width: Some(detail),
        });
    }
    let line_end = if crlf { LineEnd::Crlf } else { LineEnd::Any };
    Ok(Layout {
        format: Format::FixedWidth {
            line_end: Item::detected(line_end, if crlf { 90 } else { 60 }),
            records,
        },
        encoding: enc,
        header: Item::detected(false, 100),
        columns: vec![text_column("col_1", 1, detail)],
        checks: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_header_line_of_another_width_is_a_header_record() {
        let raw = b"H00000002\r\nD0001  ABC  \r\nD0002  DEF  \r\n";
        let l = detect_fixed(raw, None).unwrap();
        assert_eq!(l.records().len(), 2);
        assert_eq!(l.records()[0].role, Role::Header);
        assert_eq!(l.columns[0].end, Some(12));
        assert!(matches!(
            l.format,
            Format::FixedWidth { ref line_end, .. } if line_end.value == LineEnd::Crlf
        ));
        let plain = detect_fixed(b"AAAA  11\nBBBB  22\n", None).unwrap();
        assert!(plain.records().is_empty());
        assert!(detect_fixed(b"   \n", None).is_err());
    }
}

//! A later fixed-width file against its saved layout (decision 0114,
//! amendment of 2026-12-27, rulings 1–3 and 8): its lines' ends, each
//! record type's width and each declared padding, over the first bytes.
//! A plano whose lines are another width, or whose fields are padded
//! another way, is not this version: the set's newest version that reads
//! it wins, else the file is held out as a change.

use crate::codes::LayoutCode;
use crate::layout::Layout;
use crate::matching::{Mismatch, Plan};
use crate::records_fixed::{classify, cut, LineEnd, Role};
use crate::types::ColumnType;

/// At least nine in ten lines must agree.
fn most(hits: usize, of: usize) -> bool {
    hits * 10 >= of * 9
}

fn line_end_matches(declared: LineEnd, sample: &[u8]) -> bool {
    let lf = sample.iter().enumerate().filter(|(_, b)| **b == b'\n');
    let mut crlf = 0;
    let mut bare = 0;
    for (i, _) in lf {
        if i > 0 && sample[i - 1] == b'\r' {
            crlf += 1;
        } else {
            bare += 1;
        }
    }
    match declared {
        LineEnd::Any => true,
        LineEnd::Crlf => bare == 0,
        LineEnd::Lf => crlf == 0,
    }
}

/// Checks a fixed-width file's sample (`text`, decoded; `raw`, its bytes).
pub(crate) fn check(saved: &Layout, text: &str, raw: &[u8]) -> Result<Plan, Mismatch> {
    let crate::layout::Format::FixedWidth { line_end, records } = &saved.format else {
        return Ok(Plan::of(saved));
    };
    if !line_end_matches(line_end.value, raw) {
        return Err(Mismatch {
            item: Some("line_end"),
            ..Mismatch::of(LayoutCode::LayoutMismatch)
        });
    }
    let whole = raw.len() < crate::SAMPLE_BYTES;
    let mut lines: Vec<Vec<char>> = text
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l).chars().collect())
        .collect();
    if !text.ends_with('\n') && lines.len() > 1 && !whole {
        lines.pop();
    }
    lines.retain(|l: &Vec<char>| !l.is_empty());
    let n = lines.len();
    let mut width_seen = 0;
    let mut width_ok = 0;
    let mut unknown = 0;
    let mut details: Vec<&Vec<char>> = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        let r = classify(records, l, (i == 0, whole && i + 1 == n));
        match r {
            Err(()) => unknown += 1,
            Ok(r) => {
                if let Some(w) = r.and_then(|r| r.width) {
                    width_seen += 1;
                    width_ok += usize::from(l.len() == w as usize);
                }
                if r.is_none_or(|r| r.role == Role::Detail) {
                    details.push(l);
                }
            }
        }
    }
    if !most(width_ok, width_seen) || !most(n - unknown, n) {
        return Err(Mismatch::of(LayoutCode::FileWidthChanged));
    }
    let fields = || saved.field_columns().filter(|c| c.start.is_some());
    let misaligned: Vec<String> = fields()
        .filter_map(|c| {
            let a = c.align?;
            let texts: Vec<String> = details
                .iter()
                .map(|l| cut(l, c.start.unwrap_or(1), c.end.unwrap_or(0)))
                .filter(|t| !t.trim().is_empty())
                .collect();
            let fit = texts.iter().filter(|t| a.fits(t)).count();
            (!texts.is_empty() && !most(fit, texts.len())).then(|| c.name.clone())
        })
        .collect();
    if !misaligned.is_empty() {
        return Err(Mismatch {
            item: Some("align"),
            columns: misaligned,
            ..Mismatch::of(LayoutCode::LayoutMismatch)
        });
    }
    let drift = fields()
        .filter(|c| c.ty.value != ColumnType::TEXT && c.steps.is_empty())
        .filter(|c| {
            let vals: Vec<String> = details
                .iter()
                .map(|l| cut(l, c.start.unwrap_or(1), c.end.unwrap_or(0)))
                .filter(|t| !t.trim().is_empty())
                .collect();
            let bad = vals.iter().filter(|v| c.ty.value.parse(v).is_err()).count();
            !vals.is_empty() && bad * 2 > vals.len()
        })
        .map(|c| c.name.clone())
        .collect();
    Ok(Plan {
        drift,
        ..Plan::of(saved)
    })
}

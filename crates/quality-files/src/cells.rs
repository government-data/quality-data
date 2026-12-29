//! A record's values under its columns (decision 0114, amendment of
//! 2026-12-27, rulings 4 and 6): each column's text from where it comes
//! (the record's field, an earlier column, the sheet or record type, the
//! date in the file's name, a constant, the header's metadata), its steps
//! run, then its type read. The first column that fails names the row's
//! reject. One pure function for delimited records, sheets' rows and
//! fixed-width lines, the converter's and the editor's preview alike.

use std::collections::BTreeMap;

use crate::codes::RejectReason;
use crate::layout::{Column, ColumnFrom};
use crate::records_fixed::Metadata;
use crate::select::NamePattern;
use crate::steps;
use crate::types::{ColumnType, Value};

/// What a row's columns may read besides its fields.
#[derive(Debug, Clone, Copy)]
pub struct Context<'a> {
    /// The sheet's name, or the record type's.
    pub part: Option<&'a str>,
    /// The file's name (as landed: its folders included).
    pub file: &'a str,
    pub metadata: &'a Metadata,
}

/// The column that failed, why, and its text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failed {
    pub column: String,
    pub reason: RejectReason,
    pub text: String,
}

/// The date a file's name carries by `pattern` (its base name tried, then
/// the whole name), a reduced year read from `base_year` on.
#[must_use]
pub fn file_date(pattern: &str, base_year: Option<i32>, name: &str) -> Option<i32> {
    let p = NamePattern::parse_based(pattern, base_year)?;
    let base = name.rsplit('/').next().unwrap_or(name);
    let d = p.read(base).or_else(|| p.read(name))??;
    use chrono::Datelike;
    crate::dates::days(d.year(), d.month() as i32, d.day() as i32)
}

/// The values of a row: `field(k)` gives the k-th field column's text (or
/// why it has none).
pub fn build(
    columns: &[Column],
    field: &mut dyn FnMut(usize) -> Result<String, RejectReason>,
    ctx: &Context<'_>,
) -> Result<Vec<Value>, Failed> {
    let mut texts: BTreeMap<&str, String> = BTreeMap::new();
    let mut values = Vec::with_capacity(columns.len());
    let mut k = 0;
    for col in columns {
        let fail = |reason, text: String| Failed {
            column: col.name.clone(),
            reason,
            text,
        };
        let raw = match &col.from {
            ColumnFrom::Field => {
                let t = field(k).map_err(|r| fail(r, String::new()))?;
                k += 1;
                t
            }
            ColumnFrom::Column { name } => texts.get(name.as_str()).cloned().unwrap_or_default(),
            ColumnFrom::Part => ctx.part.unwrap_or_default().to_owned(),
            ColumnFrom::Constant { value } => value.clone(),
            ColumnFrom::FileDate { pattern, base_year } => {
                match file_date(pattern, *base_year, ctx.file) {
                    Some(d) => match &col.ty.value {
                        ColumnType::Date { format, .. } => crate::datefmt::render(d, *format),
                        _ => crate::datefmt::render(d, crate::DateFormat::Iso),
                    },
                    None => return Err(fail(RejectReason::ValueNotDate, ctx.file.to_owned())),
                }
            }
            ColumnFrom::Header { record, field: f } => {
                let v = ctx.metadata.values.get(&Metadata::key(record, f));
                values.push(v.cloned().unwrap_or(Value::Null));
                continue;
            }
        };
        let earlier = |name: &str| texts.get(name).cloned();
        let text = steps::run(&col.steps, &raw, &earlier).map_err(|r| fail(r, raw.clone()))?;
        let v = col
            .ty
            .value
            .parse(&text)
            .map_err(|r| fail(r, text.clone()))?;
        texts.insert(col.name.as_str(), text);
        values.push(v);
    }
    Ok(values)
}

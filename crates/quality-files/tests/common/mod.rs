//! Generators shared by the property tests: a table (layout and typed
//! rows) and the bytes a file of it holds.

#![allow(dead_code, unreachable_pub)]

use proptest::prelude::*;
use quality_files::{
    Column, ColumnType, DateFormat, Encoding, Format, Item, Layout, Value, SEPARATORS,
};

/// A table written as a file would be.
#[derive(Debug, Clone)]
pub struct Table {
    pub layout: Layout,
    pub rows: Vec<Vec<Value>>,
    pub crlf: bool,
    /// A UTF-8 file written with its byte order mark.
    pub bom: bool,
}

pub const DECIMAL: ColumnType = ColumnType::decimal(',', None, 2);

/// 1900-01-01 and 2099-12-31 as days since 1970-01-01.
pub const DAY_1900: i32 = -25_567;
pub const DAY_2099: i32 = 47_481;

pub fn typed() -> impl Strategy<Value = ColumnType> {
    prop_oneof![
        Just(ColumnType::Integer),
        Just(DECIMAL),
        Just(ColumnType::date(DateFormat::Dmy)),
        Just(ColumnType::date(DateFormat::Iso)),
    ]
}

pub fn value(ty: ColumnType) -> BoxedStrategy<Value> {
    match ty {
        // Under 8 digits: never a yyyymmdd date.
        ColumnType::Integer => (-9_999_999i64..9_999_999).prop_map(Value::Integer).boxed(),
        ColumnType::Decimal { scale, .. } => (-99_999_999i128..99_999_999)
            .prop_map(move |unscaled| Value::Decimal { unscaled, scale })
            .boxed(),
        ColumnType::Date { .. } => (DAY_1900..=DAY_2099).prop_map(Value::Date).boxed(),
        ColumnType::Text { .. } => "[a-zA-Záéíóúñ]{1,8}( [a-z]{1,5})?"
            .prop_map(Value::Text)
            .boxed(),
    }
}

fn encodings() -> impl Strategy<Value = Encoding> {
    prop_oneof![
        Just(Encoding::Utf8),
        Just(Encoding::Windows1252),
        Just(Encoding::Utf16Le),
        Just(Encoding::Utf16Be),
    ]
}

/// A layout every item of which detection can tell: 2–6 columns, one of
/// them text (its first value holds an `ñ`, so Windows-1252 shows), at
/// least one typed; the names distinct words.
pub fn layout() -> impl Strategy<Value = Layout> {
    (
        prop::collection::vec(typed(), 1..5),
        0usize..5,
        prop::sample::select(SEPARATORS.to_vec()),
        encodings(),
        any::<bool>(),
        prop::collection::btree_set("[a-z]{3,8}", 6),
    )
        .prop_map(|(mut types, at, sep, enc, header, names)| {
            types.insert(at.min(types.len()), ColumnType::TEXT);
            let columns = types
                .into_iter()
                .zip(names)
                .enumerate()
                .map(|(i, (ty, name))| {
                    Column::new(
                        if header {
                            name
                        } else {
                            format!("col_{}", i + 1)
                        },
                        Item::detected(ty, 100),
                    )
                })
                .collect();
            Layout {
                format: Format::Delimited {
                    separator: Item::detected(Some(sep), 100),
                    quote: Item::detected(Some('"'), 100),
                },
                encoding: Item::detected(enc, 100),
                header: Item::detected(header, 100),
                columns,
                checks: Vec::new(),
            }
        })
}

pub fn rows(layout: &Layout, n: std::ops::Range<usize>) -> BoxedStrategy<Vec<Vec<Value>>> {
    let row: Vec<BoxedStrategy<Value>> = layout
        .columns
        .iter()
        .map(|c| value(c.ty.value.clone()))
        .collect();
    prop::collection::vec(row, n).boxed()
}

pub fn table() -> impl Strategy<Value = Table> {
    layout().prop_flat_map(|l| {
        (rows(&l, 10..40), any::<bool>(), any::<bool>()).prop_map(move |(mut rows, crlf, bom)| {
            if let Some(i) = l
                .columns
                .iter()
                .position(|c| c.ty.value == ColumnType::TEXT)
            {
                rows[0][i] = Value::Text("Peña x".into());
            }
            Table {
                layout: l.clone(),
                rows,
                crlf,
                bom,
            }
        })
    })
}

/// One record's text under a layout.
pub fn line(layout: &Layout, cells: &[String]) -> String {
    let (sep, quote) = layout.delimiters();
    quality_files::join(cells, sep, quote).expect("quotable")
}

/// The lines of a table (header first when it has one).
pub fn lines(t: &Table) -> Vec<String> {
    let mut out = Vec::new();
    if t.layout.header.value {
        let names: Vec<String> = t.layout.names().iter().map(|n| (*n).to_owned()).collect();
        out.push(line(&t.layout, &names));
    }
    for r in &t.rows {
        let cells: Vec<String> = t
            .layout
            .columns
            .iter()
            .zip(r)
            .map(|(c, v)| c.ty.value.render(v))
            .collect();
        out.push(line(&t.layout, &cells));
    }
    out
}

/// The bytes of a file of these lines.
pub fn bytes_of(layout: &Layout, lines: &[String], crlf: bool) -> Vec<u8> {
    let end = if crlf { "\r\n" } else { "\n" };
    let text: String = lines.iter().map(|l| format!("{l}{end}")).collect();
    let enc = layout.encoding.value;
    let mut out = match enc {
        Encoding::Utf8 | Encoding::Windows1252 => Vec::new(),
        _ => enc.bom().to_vec(),
    };
    out.extend(enc.encode(&text).expect("encodable"));
    out
}

pub fn bytes(t: &Table) -> Vec<u8> {
    let mut out = bytes_of(&t.layout, &lines(t), t.crlf);
    if t.bom && t.layout.encoding.value == Encoding::Utf8 {
        out.splice(0..0, Encoding::Utf8.bom().iter().copied());
    }
    out
}

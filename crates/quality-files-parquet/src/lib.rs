//! A file converted to Parquet (decision 0114, points 5, 6 and 8): every
//! record `quality-files` reads under the part's layout goes either to the
//! part's Parquet, typed, or to its rejects' Parquet, with the provenance
//! columns on both:
//!
//! | Column | Data | Rejects |
//! |---|---|---|
//! | each layout column, by its Trino name | its type (`bigint`, `decimal(38,s)`, `date`, `varchar`) | `varchar`: the original text in the column that failed, null elsewhere |
//! | `_file` | `<sha256>/<name>` | the same |
//! | `_sheet` | the workbook's sheet; null for a text file | the same |
//! | `_line` | the line (a sheet's row), 1-based, the header counted | the same |
//! | `_offset` | the line's byte offset in the raw file; null for a sheet | the same |
//! | `_column`, `_reason` | — | the column that failed (none for a row-wide reason) and the reason's code |
//!
//! A row-wide reject (`row_field_count`, `row_bad_encoding`) carries no
//! text: the whole record is no column's, so no column's mask could cover
//! it; its line and offset point at it in the raw file.

use std::io::{Read, Write};
use std::sync::Arc;

use arrow_array::builder::{Date32Builder, Decimal128Builder, Int64Builder, StringBuilder};
use arrow_array::{ArrayRef, RecordBatch};
use arrow_schema::{DataType, Field, Schema, SchemaRef};
use parquet::arrow::ArrowWriter;
use parquet::basic::Compression;
use parquet::file::properties::WriterProperties;
use quality_files::sheet::Sheet;
use quality_files::{
    convert, ColumnType, ControlResult, FileRef, Layout, Metadata, Outcome, Plan, Provenance,
    ReadError, Reject, Row, Tally, Value, DECIMAL_PRECISION, PROVENANCE,
};

/// A file's rejects counted by column (none: row-wide) and reason.
pub type RejectCounts = std::collections::BTreeMap<(Option<String>, &'static str), u64>;

/// What a conversion counted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Converted {
    pub tally: Tally,
    /// Its rejects by column (the Trino name) and reason.
    pub rejects: RejectCounts,
    /// A fixed-width file's header and trailer fields.
    pub metadata: Metadata,
    /// The layout's control totals against the metadata.
    pub controls: Vec<ControlResult>,
}

/// Rows per record batch written.
const BATCH: usize = 8192;

/// The rejects' own columns.
pub const REJECT_COLUMNS: [&str; 2] = ["_column", "_reason"];

/// Why a file was not converted.
#[derive(Debug)]
pub enum ConvertError {
    /// The file could not be read under its layout (a record past the
    /// longest, an I/O error): the cut fails `file_unreadable`.
    Read(ReadError),
    /// Writing the Parquet failed.
    Write(String),
}

impl std::fmt::Display for ConvertError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Read(e) => write!(f, "reading the file: {e:?}"),
            Self::Write(e) => write!(f, "writing Parquet: {e}"),
        }
    }
}

impl std::error::Error for ConvertError {}

fn write_err(e: impl std::fmt::Display) -> ConvertError {
    ConvertError::Write(e.to_string())
}

fn data_type(t: &ColumnType) -> DataType {
    match t {
        ColumnType::Integer => DataType::Int64,
        ColumnType::Decimal { scale, .. } => {
            DataType::Decimal128(DECIMAL_PRECISION, i8::try_from(*scale).unwrap_or(0))
        }
        ColumnType::Date { .. } => DataType::Date32,
        ColumnType::Text { .. } => DataType::Utf8,
    }
}

fn provenance_fields() -> Vec<Field> {
    vec![
        Field::new(PROVENANCE[0], DataType::Utf8, false),
        Field::new(PROVENANCE[1], DataType::Utf8, true),
        Field::new(PROVENANCE[2], DataType::Int64, false),
        Field::new(PROVENANCE[3], DataType::Int64, true),
    ]
}

/// The part's Parquet schema: its table's columns (`names`, the Trino
/// names in the table's order) typed, then the provenance.
#[must_use]
pub fn data_schema(layout: &Layout, names: &[String]) -> SchemaRef {
    let mut fields: Vec<Field> = names
        .iter()
        .zip(&layout.table_columns())
        .map(|(n, c)| Field::new(n, data_type(&c.ty.value), true))
        .collect();
    fields.extend(provenance_fields());
    Arc::new(Schema::new(fields))
}

/// The rejects' Parquet schema: its columns as text, the provenance, the
/// column that failed and why.
#[must_use]
pub fn rejects_schema(names: &[String]) -> SchemaRef {
    let mut fields: Vec<Field> = names
        .iter()
        .map(|n| Field::new(n, DataType::Utf8, true))
        .collect();
    fields.extend(provenance_fields());
    fields.extend(
        REJECT_COLUMNS
            .iter()
            .map(|c| Field::new(*c, DataType::Utf8, true)),
    );
    Arc::new(Schema::new(fields))
}

/// The value of `_file`: the content and the name it came under.
#[must_use]
pub fn file_value(at: &Provenance) -> String {
    quality_files::file_value(&at.sha256, &at.file)
}

struct ProvenanceCols {
    file: StringBuilder,
    sheet: StringBuilder,
    line: Int64Builder,
    offset: Int64Builder,
}

impl ProvenanceCols {
    fn new() -> Self {
        Self {
            file: StringBuilder::new(),
            sheet: StringBuilder::new(),
            line: Int64Builder::new(),
            offset: Int64Builder::new(),
        }
    }

    fn push(&mut self, at: &Provenance) {
        self.file.append_value(file_value(at));
        self.sheet.append_option(at.sheet.as_deref());
        self.line
            .append_value(i64::try_from(at.line).unwrap_or(i64::MAX));
        self.offset
            .append_option(at.offset.map(|o| i64::try_from(o).unwrap_or(i64::MAX)));
    }

    fn finish(&mut self, out: &mut Vec<ArrayRef>) {
        out.push(Arc::new(self.file.finish()));
        out.push(Arc::new(self.sheet.finish()));
        out.push(Arc::new(self.line.finish()));
        out.push(Arc::new(self.offset.finish()));
    }
}

enum Col {
    Int(Int64Builder),
    Dec(Decimal128Builder, u8),
    Date(Date32Builder),
    Text(StringBuilder),
}

impl Col {
    fn of(t: &ColumnType) -> Self {
        match t {
            ColumnType::Integer => Self::Int(Int64Builder::new()),
            ColumnType::Decimal { scale, .. } => Self::Dec(
                Decimal128Builder::new()
                    .with_precision_and_scale(DECIMAL_PRECISION, i8::try_from(*scale).unwrap_or(0))
                    .unwrap_or_default(),
                *scale,
            ),
            ColumnType::Date { .. } => Self::Date(Date32Builder::new()),
            ColumnType::Text { .. } => Self::Text(StringBuilder::new()),
        }
    }

    fn push(&mut self, v: &Value) {
        match (self, v) {
            (Self::Int(b), Value::Integer(i)) => b.append_value(*i),
            (Self::Dec(b, scale), Value::Decimal { unscaled, scale: s }) if s == scale => {
                b.append_value(*unscaled);
            }
            (Self::Date(b), Value::Date(d)) => b.append_value(*d),
            (Self::Text(b), Value::Text(t)) => b.append_value(t),
            (Self::Int(b), _) => b.append_null(),
            (Self::Dec(b, _), _) => b.append_null(),
            (Self::Date(b), _) => b.append_null(),
            (Self::Text(b), _) => b.append_null(),
        }
    }

    fn finish(&mut self) -> ArrayRef {
        match self {
            Self::Int(b) => Arc::new(b.finish()),
            Self::Dec(b, scale) => Arc::new(
                b.finish()
                    .with_precision_and_scale(DECIMAL_PRECISION, i8::try_from(*scale).unwrap_or(0))
                    .unwrap_or_else(|_| arrow_array::Decimal128Array::from(Vec::<i128>::new())),
            ),
            Self::Date(b) => Arc::new(b.finish()),
            Self::Text(b) => Arc::new(b.finish()),
        }
    }
}

struct DataBatch {
    schema: SchemaRef,
    cols: Vec<Col>,
    prov: ProvenanceCols,
    len: usize,
}

impl DataBatch {
    fn new(layout: &Layout, schema: SchemaRef) -> Self {
        Self {
            schema,
            cols: layout
                .table_columns()
                .iter()
                .map(|c| Col::of(&c.ty.value))
                .collect(),
            prov: ProvenanceCols::new(),
            len: 0,
        }
    }

    fn push(&mut self, row: &Row) {
        for (c, v) in self.cols.iter_mut().zip(&row.values) {
            c.push(v);
        }
        self.prov.push(&row.at);
        self.len += 1;
    }

    fn take(&mut self) -> Result<RecordBatch, ConvertError> {
        let mut arrays: Vec<ArrayRef> = self.cols.iter_mut().map(Col::finish).collect();
        self.prov.finish(&mut arrays);
        self.len = 0;
        RecordBatch::try_new(self.schema.clone(), arrays).map_err(write_err)
    }
}

struct RejectBatch {
    schema: SchemaRef,
    names: Vec<String>,
    cols: Vec<StringBuilder>,
    prov: ProvenanceCols,
    column: StringBuilder,
    reason: StringBuilder,
    len: usize,
    counts: RejectCounts,
}

impl RejectBatch {
    fn new(names: &[String], layout: &Layout, schema: SchemaRef) -> Self {
        Self {
            schema,
            names: layout.names(),
            cols: names.iter().map(|_| StringBuilder::new()).collect(),
            prov: ProvenanceCols::new(),
            column: StringBuilder::new(),
            reason: StringBuilder::new(),
            len: 0,
            counts: RejectCounts::new(),
        }
    }

    /// `trino`: the Trino names, in the layout's order.
    fn push(&mut self, r: &Reject, trino: &[String]) {
        let at = r
            .column
            .as_deref()
            .and_then(|c| self.names.iter().position(|n| n == c));
        for (i, b) in self.cols.iter_mut().enumerate() {
            if Some(i) == at {
                b.append_value(&r.text);
            } else {
                b.append_null();
            }
        }
        self.prov.push(&r.at);
        let column = at.and_then(|i| trino.get(i)).cloned();
        self.column.append_option(column.as_deref());
        self.reason.append_value(r.reason.code());
        *self.counts.entry((column, r.reason.code())).or_default() += 1;
        self.len += 1;
    }

    fn take(&mut self) -> Result<RecordBatch, ConvertError> {
        let mut arrays: Vec<ArrayRef> = self
            .cols
            .iter_mut()
            .map(|b| Arc::new(b.finish()) as ArrayRef)
            .collect();
        self.prov.finish(&mut arrays);
        arrays.push(Arc::new(self.column.finish()));
        arrays.push(Arc::new(self.reason.finish()));
        self.len = 0;
        RecordBatch::try_new(self.schema.clone(), arrays).map_err(write_err)
    }
}

fn properties() -> WriterProperties {
    WriterProperties::builder()
        .set_compression(Compression::SNAPPY)
        .build()
}

/// Converts the file read from `src` under `layout` and `plan`: its rows
/// to `data`, its rejects to `rejects`, both Parquet with `names` (the
/// Trino names of the layout's columns). The counts on success.
pub fn to_parquet<R: Read, D: Write + Send, J: Write + Send>(
    src: R,
    layout: &Layout,
    plan: &Plan,
    file: &FileRef,
    names: &[String],
    data: D,
    rejects: J,
) -> Result<Converted, ConvertError> {
    let mut conversion = convert(src, layout, plan, file);
    let counts = write(conversion.by_ref(), layout, names, data, rejects)?;
    Ok(Converted {
        tally: conversion.tally(),
        rejects: counts,
        controls: conversion.controls(),
        metadata: conversion.metadata().clone(),
    })
}

/// Converts a workbook's sheets under `layout`, each with its plan, as
/// [`to_parquet`] a text file (`_sheet` each row's sheet, `_offset` null):
/// the layout's sheet, then the ones it also reads, into one table.
pub fn sheet_to_parquet<D: Write + Send, J: Write + Send>(
    sheets: &[(Sheet, Plan)],
    layout: &Layout,
    file: &FileRef,
    names: &[String],
    data: D,
    rejects: J,
) -> Result<Converted, ConvertError> {
    let refs: Vec<FileRef> = sheets
        .iter()
        .map(|(sheet, _)| FileRef {
            sheet: Some(sheet.name.clone()),
            ..file.clone()
        })
        .collect();
    let mut runs: Vec<_> = sheets
        .iter()
        .zip(&refs)
        .map(|((sheet, plan), f)| quality_files::sheet::convert(sheet, layout, plan, f))
        .collect();
    let counts = {
        let all = runs.iter_mut().flat_map(|c| c.by_ref().map(Ok));
        write(all, layout, names, data, rejects)?
    };
    let mut tally = Tally::default();
    for c in &runs {
        let t = c.tally();
        tally.read += t.read;
        tally.loaded += t.loaded;
        tally.rejected += t.rejected;
        tally.blank += t.blank;
    }
    Ok(Converted {
        tally,
        rejects: counts,
        controls: Vec::new(),
        metadata: Metadata::default(),
    })
}

/// Writes each outcome to the data's or the rejects' Parquet.
fn write<I, D, J>(
    outcomes: I,
    layout: &Layout,
    names: &[String],
    data: D,
    rejects: J,
) -> Result<RejectCounts, ConvertError>
where
    I: Iterator<Item = Result<Outcome, ReadError>>,
    D: Write + Send,
    J: Write + Send,
{
    let ds = data_schema(layout, names);
    let rs = rejects_schema(names);
    let mut dw = ArrowWriter::try_new(data, ds.clone(), Some(properties())).map_err(write_err)?;
    let mut rw =
        ArrowWriter::try_new(rejects, rs.clone(), Some(properties())).map_err(write_err)?;
    let mut db = DataBatch::new(layout, ds);
    let mut rb = RejectBatch::new(names, layout, rs);
    for out in outcomes {
        match out.map_err(ConvertError::Read)? {
            Outcome::Loaded(row) => {
                db.push(&row);
                if db.len == BATCH {
                    dw.write(&db.take()?).map_err(write_err)?;
                }
            }
            Outcome::Rejected(r) => {
                rb.push(&r, names);
                if rb.len == BATCH {
                    rw.write(&rb.take()?).map_err(write_err)?;
                }
            }
        }
    }
    if db.len > 0 {
        dw.write(&db.take()?).map_err(write_err)?;
    }
    if rb.len > 0 {
        rw.write(&rb.take()?).map_err(write_err)?;
    }
    dw.close().map_err(write_err)?;
    rw.close().map_err(write_err)?;
    Ok(rb.counts)
}

#[cfg(test)]
mod tests;

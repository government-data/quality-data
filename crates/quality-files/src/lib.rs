//! A file in the lake is a source like any other (decision 0114): the pure
//! core of reading one, with no I/O of its own (bytes, or a reader the shell
//! passes in).
//!
//! - [`detect`]: a layout guessed from a file's first bytes ([`encoding`],
//!   separator, quote, [`header`], columns and their types via [`kind`]),
//!   each item marked detected with a confidence for a person to confirm.
//! - [`check`]: a later file against its saved layout: the [`Plan`] to read
//!   it, or the typed [`Mismatch`] the cut fails with ([`LayoutCode`]).
//! - [`Records`] and [`convert`] / [`convert_row`]: records cut from the
//!   raw bytes and read under the layout, each loaded ([`Row`]) or rejected
//!   ([`Reject`], [`RejectReason`]) with its [`Provenance`]; [`line_at`]
//!   finds one again by its offset.
//! - [`files_for_cut`] and [`files_read`]: which files a cut loads and
//!   which loaded rows it reads, by landed order and content only;
//!   [`file_date`] and [`dated`] say a file's date, for display.
//!
//! - [`binary_format`]: what a landed file is when it is not text: a
//!   workbook ([`sheet`]: Excel, OpenDocument) is read, anything else
//!   (Parquet, an archive, other binary) refused at landing.
//! - [`sheet`]: a workbook's sheets, a sheet's layout guessed and checked,
//!   its rows converted as a text file's records are.
//!
//! - [`location`]: where a source's raw files are (the landing, a data
//!   bucket of the lake, an S3-compatible store) and what a listing of
//!   it changed.
//!
//! Fixed width (Phase 2) extends [`Format`]; see its notes.

mod codes;
mod convert;
mod dates;
mod detect;
mod encoding;
mod layout;
pub mod location;
mod matching;
mod records;
mod select;
pub mod sets;
pub mod sheet;
mod sniff;
mod split;
mod types;

pub use codes::{LayoutCode, RejectReason};
pub use convert::{
    convert, convert_row, Conversion, FileRef, Outcome, Provenance, Reject, Row, Tally, PROVENANCE,
};
pub use detect::{
    detect, detect_with, header, looks_fixed_width, Hints, QUOTE, SAMPLE_BYTES, SAMPLE_RECORDS,
    SEPARATORS,
};
pub use encoding::{encoding, Encoding};
pub use layout::{Column, Format, Item, Layout, Origin};
pub use matching::{check, Mismatch, Plan};
pub use records::{line_at, RawRecord, ReadError, Records, MAX_RECORD};
pub use select::{
    dated, file_date, file_value, files_for_cut, files_read, loads_read, readable_only, reload_due,
    rows_read, Arrived, CdcNotSupported, FileRead, LoadStrategy, Loaded, NamePattern, Pick, Picked,
    Reload,
};
pub use sniff::{binary_format, BinaryFormat, ACCEPTED, SNIFF_BYTES};
pub use split::{join, records, split};
pub use types::{
    confidence, date, kind, ColumnType, DateFormat, Value, DECIMAL_PRECISION, MIXED_CONFIDENCE,
    TYPE_SHARE,
};

/// The explorer's levels for a files source, outermost first (decision
/// 0114, point 2): what server, database, schema and table are for SQL.
pub const TREE: [&str; 4] = ["source", "folder", "series", "part"];

//! The typed codes (decision 0114, points 8 and 9): a layout code fails the
//! cut, a reject reason sends one row to the rejects. Each has its es/en
//! text in the web's `locales/*.json`: layout codes under `cuts.why`, as
//! `source_column_gone`, reject reasons under `files.rejects`.

use serde::{Deserialize, Serialize};

/// Why a file cannot be read under its saved layout: the cut fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LayoutCode {
    /// A mapped column is missing from the file's header.
    SourceColumnGone,
    /// A mapped sheet is missing from the workbook (Excel, Phase 2).
    SheetGone,
    /// Separator, quote, encoding, header row or fixed width changed.
    LayoutMismatch,
    /// No header, and another number of fields per row.
    FileWidthChanged,
    /// The mapped columns are all there, in another order.
    FileColumnsReordered,
    /// Not the declared format (binary, empty where a header is due, a
    /// record that never ends).
    FileUnreadable,
    /// Over Excel's caps (Phase 2).
    FileLimits,
    /// Over 2 GiB (ruling 9).
    FileTooLarge,
    /// No file for the cut.
    FileNotArrived,
}

impl LayoutCode {
    /// Every code, for the texts' completeness test.
    pub const ALL: [Self; 9] = [
        Self::SourceColumnGone,
        Self::SheetGone,
        Self::LayoutMismatch,
        Self::FileWidthChanged,
        Self::FileColumnsReordered,
        Self::FileUnreadable,
        Self::FileLimits,
        Self::FileTooLarge,
        Self::FileNotArrived,
    ];

    /// The snake_case code the APIs, logs and texts use.
    pub fn code(self) -> &'static str {
        match self {
            Self::SourceColumnGone => "source_column_gone",
            Self::SheetGone => "sheet_gone",
            Self::LayoutMismatch => "layout_mismatch",
            Self::FileWidthChanged => "file_width_changed",
            Self::FileColumnsReordered => "file_columns_reordered",
            Self::FileUnreadable => "file_unreadable",
            Self::FileLimits => "file_limits",
            Self::FileTooLarge => "file_too_large",
            Self::FileNotArrived => "file_not_arrived",
        }
    }
}

/// Why one row went to the rejects: the rest of the file loads (ruling 6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RejectReason {
    ValueNotInteger,
    ValueNotDecimal,
    ValueNotDate,
    /// Longer than its column's text allows.
    ValueTooLong,
    /// Another number of fields than the file's header (or layout) has.
    RowFieldCount,
    /// Bytes that are not text in the layout's encoding.
    RowBadEncoding,
    /// An Excel formula cell with no saved value (Phase 2).
    FormulaWithoutValue,
    /// A `slice` step's positions past the text's length.
    ValueSliceOutOfRange,
    /// A `map` step's list has no such value and no default.
    ValueNotMapped,
    /// A `split` step's piece is not there.
    ValueSplitMissing,
    /// A fixed-width line no record type takes.
    RowRecordUnknown,
    /// A fixed-width line of another width than its record type's.
    RowWidth,
}

impl RejectReason {
    /// Every reason, for the texts' completeness test.
    pub const ALL: [Self; 12] = [
        Self::ValueNotInteger,
        Self::ValueNotDecimal,
        Self::ValueNotDate,
        Self::ValueTooLong,
        Self::RowFieldCount,
        Self::RowBadEncoding,
        Self::FormulaWithoutValue,
        Self::ValueSliceOutOfRange,
        Self::ValueNotMapped,
        Self::ValueSplitMissing,
        Self::RowRecordUnknown,
        Self::RowWidth,
    ];

    /// The snake_case code the rejects table, logs and texts use.
    pub fn code(self) -> &'static str {
        match self {
            Self::ValueNotInteger => "value_not_integer",
            Self::ValueNotDecimal => "value_not_decimal",
            Self::ValueNotDate => "value_not_date",
            Self::ValueTooLong => "value_too_long",
            Self::RowFieldCount => "row_field_count",
            Self::RowBadEncoding => "row_bad_encoding",
            Self::FormulaWithoutValue => "formula_without_value",
            Self::ValueSliceOutOfRange => "value_slice_out_of_range",
            Self::ValueNotMapped => "value_not_mapped",
            Self::ValueSplitMissing => "value_split_missing",
            Self::RowRecordUnknown => "row_record_unknown",
            Self::RowWidth => "row_width",
        }
    }
}

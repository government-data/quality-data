//! How a mapping's table loads on each cut (decision 0109): the
//! strategies, their options and their checks.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::ReadFrom;

/// The longest overlap an incremental load re-reads, in days.
pub const MAX_OVERLAP_DAYS: u32 = 31;

/// How a cut loads its table (decision 0109).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Load {
    pub strategy: LoadStrategy,
    /// The mapped date field the load advances by: an `incremental`
    /// one's window field (its own by default), an `upsert` one's field
    /// the source moves when it changes a row (required).
    pub field: Option<String>,
    /// The days before the last load an `incremental` load reads again,
    /// for rows that came late: 0 to 31.
    #[serde(default)]
    #[schemars(range(min = 0, max = 31))]
    pub overlap_days: u32,
    /// How an `incremental` load takes corrections at the source.
    #[serde(default)]
    pub corrections: Corrections,
    /// A cut that reads the whole window again, beside the corrections.
    pub reload: Option<Reload>,
    /// An `upsert`'s source column the source moves forward on every
    /// change, instead of a date `field`: SQL Server's `rowversion`, or an
    /// increasing integer. It need not be mapped.
    pub version: Option<String>,
}

/// The load strategies (decision 0109, point 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LoadStrategy {
    /// Each cut reads the whole table, or its window: its own copy.
    Snapshot,
    /// Each cut reads the whole table, or its window, and the lake keeps
    /// the newest cut only: earlier cuts are read at their snapshots.
    Replace,
    /// Each cut reads the days since the last accepted load, less the
    /// overlap; the window is read across the loads, one copy per row.
    Incremental,
    /// Each cut reads the rows whose `field` moved since the last accepted
    /// load, less the overlap; a cut reads each `key`'s newest row.
    Upsert,
    /// Each cut reads the changes the source's change log recorded since
    /// the last accepted load (SQL Server Change Tracking, PostgreSQL
    /// logical decoding), deletions too; a cut reads each `key`'s newest
    /// row, a deleted key none.
    Cdc,
}

/// How an `incremental` load takes corrections (decision 0109, point 1).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Corrections {
    /// A correction is a new row with its own date: nothing to detect.
    #[default]
    Reversal,
    /// Rows are rewritten or deleted in place: each cut compares the
    /// source's rows and hash per day of the window with the last
    /// accepted load's and reads again the days that differ (SQL Server).
    Fingerprint,
}

/// The whole window read again on the first cut of each period.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Reload {
    pub every: ReloadEvery,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReloadEvery {
    Weekly,
    Monthly,
}

/// An `upsert` or `cdc` load as a cut compiles it: read by key across
/// the loads since the last whole one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keyed<'a> {
    /// `Upsert` or `Cdc`.
    pub strategy: LoadStrategy,
    /// The key's fields (silver's columns) and source columns (bronze's).
    pub key: Vec<(&'a str, &'a str)>,
    /// An `upsert`'s changed field and its source column.
    pub changed: Option<(&'a str, &'a str)>,
    /// An `upsert`'s version column instead (`rowversion`, an increasing
    /// integer): read between two versions, as `cdc` is.
    pub version: Option<&'a str>,
    pub overlap_days: u32,
    pub reload: Option<ReloadEvery>,
}

/// An `incremental` load as a cut compiles it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Incremental<'a> {
    /// The mapped field (silver's column).
    pub field: &'a str,
    /// Its source column (bronze's).
    pub column: &'a str,
    /// The window's days.
    pub days: u32,
    pub overlap_days: u32,
    pub reload: Option<ReloadEvery>,
    pub corrections: Corrections,
}

impl ReadFrom {
    /// No load; a `snapshot` or `replace` one with nothing else; an
    /// `incremental` one on the window's field with an overlap of 0 to 31
    /// days, or with no window and nothing else (a files source's); an `upsert` one on a field with an overlap of 0 to 31 days;
    /// a `cdc` one with no field nor overlap. Only `incremental` takes
    /// corrections, `snapshot` and `replace` no reload. The key and the
    /// field's type are the mapping's checks ([`Mapping::check`]).
    pub(super) fn load_is_valid(&self) -> bool {
        let Some(load) = &self.load else {
            return true;
        };
        let no_corrections = load.corrections == Corrections::Reversal;
        match load.strategy {
            LoadStrategy::Snapshot | LoadStrategy::Replace => {
                load.field.is_none()
                    && load.version.is_none()
                    && load.overlap_days == 0
                    && load.reload.is_none()
                    && no_corrections
            }
            LoadStrategy::Upsert => {
                // A date field with its overlap, or a version with none.
                let by_date = load.field.is_some()
                    && load.version.is_none()
                    && load.overlap_days <= MAX_OVERLAP_DAYS;
                let by_version = load.field.is_none()
                    && load.version.as_ref().is_some_and(|v| !v.trim().is_empty())
                    && load.overlap_days == 0;
                (by_date || by_version) && no_corrections
            }
            LoadStrategy::Cdc => {
                load.field.is_none()
                    && load.version.is_none()
                    && load.overlap_days == 0
                    && no_corrections
            }
            LoadStrategy::Incremental => match &self.window {
                Some(w) => {
                    load.overlap_days <= MAX_OVERLAP_DAYS
                        && load.version.is_none()
                        && load.field.as_ref().is_none_or(|f| *f == w.field)
                }
                // A files source's (decision 0114, ruling 11 of
                // 2026-12-21): every new file whole, nothing to advance by.
                // A SQL source's extract refuses it (no window to read by).
                None => {
                    load.field.is_none()
                        && load.version.is_none()
                        && load.overlap_days == 0
                        && no_corrections
                }
            },
        }
    }
}

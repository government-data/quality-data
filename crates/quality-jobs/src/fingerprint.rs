//! A `fingerprint` job's bundle (decision 0109): what an extract needs to
//! know of its source before it reads, read by the source's own engine as
//! the dataset's extract user.
//!
//! - `corrections: fingerprint`: the source's rows and hash per day of the
//!   window; the core compares them with the last accepted load's and the
//!   extract reads again the days that differ.
//! - an `upsert` by version: its counter's bound now.
//! - `cdc`: the source's change version and the oldest it keeps changes
//!   after; on PostgreSQL the dataset's slot is first advanced to the last
//!   accepted load's position.

use quality::bundle::{Bundle, Expect};
use quality_rules_trino as trino;
use quality_rules_trino::{Cut, TablePath};

use crate::steps::Steps;
use crate::{CompileError, Job};

/// The id of the statement whose rows are the fingerprints.
pub const FINGERPRINTS: &str = "fingerprints";

/// The most days a fingerprint reads: the longest window and one.
pub const MAX_FINGERPRINT_DAYS: u64 = 3661;

/// The id of the statement whose row is a `cdc` source's version.
pub const SOURCE_VERSION: &str = "source_version";

/// The id of the statement advancing a PostgreSQL slot.
pub const ADVANCE_SLOT: &str = "advance_slot";

/// The source's engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Engine {
    SqlServer,
    Postgres,
}

/// What a fingerprint reads of the source's table.
#[derive(Debug, Clone, Copy)]
pub enum Probe<'a> {
    /// Its window's `column` and the mapped `columns`, over the window's
    /// `days`.
    Days {
        engine: Engine,
        column: &'a str,
        columns: &'a [&'a str],
        days: u32,
    },
    /// Its change log's version, a PostgreSQL slot advanced first to the
    /// last accepted load's position (`advance`).
    Version {
        log: trino::ChangeLog<'a>,
        advance: Option<i64>,
    },
    /// An `upsert`'s version counter bound now.
    Counter { counter: trino::Counter<'a> },
}

/// What a fingerprint reads: the source's table and what of it.
#[derive(Debug, Clone)]
pub struct FingerprintInput<'a> {
    /// `src_<key>`, the source's schema and table.
    pub source: TablePath,
    pub probe: Probe<'a>,
}

/// The fingerprint's bundle: one read of the source as the job's user.
pub fn fingerprint(job: &Job<'_>, input: &FingerprintInput<'_>) -> Result<Bundle, CompileError> {
    job.dataset()?;
    let cut =
        Cut::parse(job.cut.ok_or(CompileError::Incomplete("cut"))?).map_err(trino::Error::from)?;
    let columns = |c: &[(&str, &str)]| -> Vec<(String, String)> {
        c.iter()
            .map(|(n, t)| ((*n).to_owned(), (*t).to_owned()))
            .collect()
    };
    let mut steps = Steps::default();
    match input.probe {
        Probe::Days {
            engine,
            column,
            columns: mapped,
            days,
        } => {
            let first = cut
                .days_before(days)
                .ok_or(CompileError::Incomplete("cut"))?;
            let read = match engine {
                Engine::SqlServer => trino::source_fingerprints,
                Engine::Postgres => trino::pg_fingerprints,
            };
            steps.job_read(
                FINGERPRINTS.into(),
                read(&input.source, column, mapped, (&first, &cut))?,
                Expect::Rows {
                    columns: columns(&trino::FINGERPRINT_COLUMNS),
                    max_rows: MAX_FINGERPRINT_DAYS,
                },
            );
            steps.source_reads_last();
        }
        Probe::Version { log, advance } => {
            if let (trino::ChangeLog::LogicalDecoding { slot }, Some(to)) = (log, advance) {
                steps.job_read(
                    ADVANCE_SLOT.into(),
                    trino::advance_slot(&input.source.catalog, slot, to)?,
                    Expect::Rows {
                        columns: vec![("end_lsn".into(), "varchar".into())],
                        max_rows: 1,
                    },
                );
                steps.source_reads_last();
            }
            steps.job_read(
                SOURCE_VERSION.into(),
                trino::source_version(&input.source, log)?,
                Expect::Rows {
                    columns: columns(&trino::SOURCE_VERSION_COLUMNS),
                    max_rows: 1,
                },
            );
            steps.source_reads_last();
        }
        Probe::Counter { counter } => {
            steps.job_read(
                SOURCE_VERSION.into(),
                trino::counter_version(&input.source, counter)?,
                Expect::Rows {
                    columns: columns(&trino::SOURCE_VERSION_COLUMNS),
                    max_rows: 1,
                },
            );
            steps.source_reads_last();
        }
    }
    Ok(job.bundle(steps))
}

#[cfg(test)]
mod tests {
    use super::*;
    use quality::bundle::RunAs;

    #[test]
    fn a_fingerprint_reads_its_source_per_day_as_the_jobs_user() {
        let job = Job {
            run: "0b9c6a1e-0000-4000-8000-000000000051",
            kind: "fingerprint",
            dataset: Some("tx"),
            cut: Some("2026-12-07"),
            attempt: 1,
            run_seq: None,
            catalog_commit: Some("c0ffee"),
        };
        let input = FingerprintInput {
            source: TablePath {
                catalog: "src_sqlserver".into(),
                namespace: "dbo".into(),
                table: "DetalladoOperaciones".into(),
            },
            probe: Probe::Days {
                engine: Engine::SqlServer,
                column: "FechaProceso",
                columns: &["IdDetalladoOperaciones", "Nit"],
                days: 365,
            },
        };
        let b = fingerprint(&job, &input).unwrap();
        assert_eq!(b.statements.len(), 1);
        let s = &b.statements[0];
        assert_eq!(
            (s.id.as_str(), s.run_as, s.reads_source),
            (FINGERPRINTS, RunAs::Job, true)
        );
        assert!(
            s.sql
                .contains("[FechaProceso] >= ''2025-12-07'' AND [FechaProceso] < ''2026-12-07''"),
            "{}",
            s.sql
        );
        let pg = FingerprintInput {
            probe: Probe::Days {
                engine: Engine::Postgres,
                column: "fecha",
                columns: &["id"],
                days: 365,
            },
            ..input.clone()
        };
        let b = fingerprint(&job, &pg).unwrap();
        assert!(b.statements[0].sql.contains("sha256(convert_to("));
    }

    #[test]
    fn a_cdc_reads_its_sources_version_after_advancing_its_slot() {
        let job = Job {
            run: "0b9c6a1e-0000-4000-8000-000000000052",
            kind: "fingerprint",
            dataset: Some("tx"),
            cut: Some("2026-12-07"),
            attempt: 1,
            run_seq: None,
            catalog_commit: Some("c0ffee"),
        };
        let source = TablePath {
            catalog: "src_pg".into(),
            namespace: "public".into(),
            table: "tx".into(),
        };
        let input = FingerprintInput {
            source: source.clone(),
            probe: Probe::Version {
                log: trino::ChangeLog::LogicalDecoding { slot: "qd_tx" },
                advance: Some(4096),
            },
        };
        let b = fingerprint(&job, &input).unwrap();
        assert!(b.well_formed());
        let ids: Vec<&str> = b.statements.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, [ADVANCE_SLOT, SOURCE_VERSION]);
        assert!(b
            .statements
            .iter()
            .all(|s| s.reads_source && s.run_as == RunAs::Job));
        let ct = FingerprintInput {
            source,
            probe: Probe::Version {
                log: trino::ChangeLog::ChangeTracking,
                advance: Some(4096),
            },
        };
        let b = fingerprint(&job, &ct).unwrap();
        assert_eq!(b.statements.len(), 1);
        assert!(b.statements[0]
            .sql
            .contains("CHANGE_TRACKING_CURRENT_VERSION()"));
    }
}

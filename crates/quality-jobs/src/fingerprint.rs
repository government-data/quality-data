//! A `fingerprint` job's bundle (decision 0109, `corrections:
//! fingerprint`): before an incremental cut's extract, the source's rows
//! and hash per day of the window, computed by the source's engine and
//! read as the dataset's extract user; the core compares them with the
//! last accepted load's and the extract reads again the days that differ.

use quality::bundle::{Bundle, Expect};
use quality_rules_trino as trino;
use quality_rules_trino::{Cut, TablePath};

use crate::steps::Steps;
use crate::{CompileError, Job};

/// The id of the statement whose rows are the fingerprints.
pub const FINGERPRINTS: &str = "fingerprints";

/// The most days a fingerprint reads: the longest window and one.
pub const MAX_FINGERPRINT_DAYS: u64 = 3661;

/// What a fingerprint reads: the source's table, its window's column and
/// the mapped columns, over the window's days.
#[derive(Debug, Clone)]
pub struct FingerprintInput<'a> {
    /// `src_<key>`, the source's schema and table.
    pub source: TablePath,
    pub column: &'a str,
    pub columns: &'a [&'a str],
    pub days: u32,
}

/// The fingerprint's bundle: one read of the source as the job's user.
pub fn fingerprint(job: &Job<'_>, input: &FingerprintInput<'_>) -> Result<Bundle, CompileError> {
    job.dataset()?;
    let cut =
        Cut::parse(job.cut.ok_or(CompileError::Incomplete("cut"))?).map_err(trino::Error::from)?;
    let first = cut
        .days_before(input.days)
        .ok_or(CompileError::Incomplete("cut"))?;
    let mut steps = Steps::default();
    steps.job_read(
        FINGERPRINTS.into(),
        trino::source_fingerprints(&input.source, input.column, input.columns, (&first, &cut))?,
        Expect::Rows {
            columns: trino::FINGERPRINT_COLUMNS
                .iter()
                .map(|(n, t)| ((*n).to_owned(), (*t).to_owned()))
                .collect(),
            max_rows: MAX_FINGERPRINT_DAYS,
        },
    );
    steps.source_reads_last();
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
            column: "FechaProceso",
            columns: &["IdDetalladoOperaciones", "Nit"],
            days: 365,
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
    }
}

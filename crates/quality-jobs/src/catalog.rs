//! A `catalog` job's bundle (decision 0090, point 7.5; the ruling of
//! 2026-12-01 on gap A): the source's Trino catalog `src_<source>` made to
//! match the source as saved, as `job_catalog`, the user that owns the
//! sources' catalogs (Trino creates and drops a catalog only for its
//! owner). It is dropped if there, then created with the source's host,
//! database and options and no secret; a source that is gone is only
//! dropped. Both statements can run twice.

use quality::bundle::Bundle;
use quality_rules_trino as trino;
use quality_rules_trino::Connector;

use crate::steps::Steps;
use crate::{CompileError, Job};

/// The source's catalog as it is to be: its connector and connection URL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CatalogInput<'a> {
    pub connector: Connector,
    pub connection_url: &'a str,
}

/// The bundle: `drop`, then `create` unless the source is gone (`None`).
pub fn catalog(
    job: &Job<'_>,
    source: &str,
    wanted: Option<CatalogInput<'_>>,
) -> Result<Bundle, CompileError> {
    let mut steps = Steps::default();
    steps.done("drop".into(), trino::drop_catalog(source)?);
    if let Some(w) = wanted {
        steps.done(
            "create".into(),
            trino::create_catalog(source, w.connector, w.connection_url)?,
        );
    }
    Ok(job.bundle(steps))
}

/// A files source's catalog (decision 0114, point 1): dropped, made again
/// as Hive over its metastore, then each part's tables over its folders.
pub fn catalog_files(
    job: &Job<'_>,
    source: &str,
    metastore: &str,
    parts: &[trino::FilesPart<'_>],
) -> Result<Bundle, CompileError> {
    let mut steps = Steps::default();
    steps.done("drop".into(), trino::drop_catalog(source)?);
    steps.done(
        "create".into(),
        trino::create_files_catalog(source, metastore)?,
    );
    for (n, p) in parts.iter().enumerate() {
        for (i, s) in trino::files_part(source, p)?.into_iter().enumerate() {
            steps.done(format!("part_{n}_{i}"), s);
        }
    }
    Ok(job.bundle(steps))
}

#[cfg(test)]
mod tests {
    use super::*;
    use quality::bundle::{Expect, RunAs};

    #[test]
    fn a_catalog_is_dropped_then_created_as_the_jobs_user_with_no_secret() {
        let job = Job {
            run: "0b9c6a1e-0000-4000-8000-000000000051",
            kind: "catalog",
            dataset: None,
            cut: None,
            attempt: 1,
            run_seq: None,
            catalog_commit: None,
        };
        let wanted = CatalogInput {
            connector: Connector::Postgresql,
            connection_url: "jdbc:postgresql://db:5432/core",
        };
        let b = catalog(&job, "core", Some(wanted)).unwrap();
        assert!(b.well_formed());
        let ids: Vec<&str> = b.statements.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["drop", "create"]);
        for s in &b.statements {
            assert_eq!(
                (s.run_as, &s.expects, s.reads_source),
                (RunAs::Job, &Expect::Done, false)
            );
        }
        assert_eq!(b.statements[0].sql, "DROP CATALOG IF EXISTS \"src_core\"");
        assert!(b.statements[1]
            .sql
            .starts_with("CREATE CATALOG \"src_core\" USING postgresql WITH ("));
        assert!(!b.statements[1].sql.contains("connection-password"));
        let cols = vec![("id".to_string(), "bigint".to_string())];
        let part = trino::FilesPart {
            series: "movs",
            part: "movs",
            columns: &cols,
            location: "s3://qd-lake/quality/landing/e/d/conv/movs/movs/",
            rejects_location: "s3://qd-lake/quality/landing/e/d/rejects/movs/movs/",
        };
        let f = catalog_files(&job, "e", "s3://qd-lake/quality/landing/e/_hive", &[part]).unwrap();
        assert!(f.well_formed());
        assert_eq!(f.statements.len(), 7);
        assert!(f.statements[1].sql.contains("USING hive"));
        assert_eq!(f.statements[2].id, "part_0_0");
        let gone = catalog(&job, "core", None).unwrap();
        assert_eq!(gone.statements.len(), 1);
        assert_eq!(gone.statements[0].id, "drop");
    }
}

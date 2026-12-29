//! A `tables` job's bundle (decision 0090, ruling 68): a source's listing
//! read from its Trino catalog's `information_schema` as the source's own
//! user, with its secrets as extra credentials; the rows (schema, table,
//! column, Trino type, whether nullable (ruling 86): names only) go back in the report, and the core
//! keeps them in `quality.source_tables`.

use quality::bundle::{Bundle, Expect};
use quality_rules_trino as trino;

use crate::steps::Steps;
use crate::{CompileError, Job};

/// The most rows a listing gives back: as many tables as the core keeps,
/// with up to 100 columns each on average.
pub const MAX_LISTING_ROWS: u64 = 1_000_000;

/// The id of the statement whose rows are the listing.
pub const LISTING: &str = "listing";

/// The id of the statement whose rows are the databases the source's login
/// may read (decision 0108), with a SQL Server source's own listing.
pub(crate) const DATABASES: &str = "databases";

/// The most databases a listing names.
pub(crate) const MAX_DATABASES: u64 = 10_000;

/// The longest answer an engine gives to who it is: one row.
const ENGINE_ROWS: u64 = 1;

/// The listing's bundle for the catalog `source` (a source's, or a key of
/// another database's), its system schemas left out; with `databases`, the
/// databases its login may read too; with `engine`, the kind's query of
/// which engine the catalog reaches (`quality::source_engine`).
pub fn tables(
    job: &Job<'_>,
    source: &str,
    system: &[&str],
    databases: bool,
    engine: Option<&str>,
) -> Result<Bundle, CompileError> {
    let mut steps = Steps::default();
    let text = |n: &str| (n.to_string(), "varchar".to_string());
    steps.job_read(
        LISTING.into(),
        trino::source_listing(source, system)?,
        Expect::Rows {
            columns: vec![
                text("table_schema"),
                text("table_name"),
                text("column_name"),
                text("data_type"),
                text("is_nullable"),
            ],
            max_rows: MAX_LISTING_ROWS,
        },
    );
    steps.source_reads_last();
    if databases {
        steps.job_read(
            DATABASES.into(),
            trino::source_databases(source)?,
            Expect::Rows {
                columns: vec![text("name")],
                max_rows: MAX_DATABASES,
            },
        );
        steps.source_reads_last();
    }
    if let Some(native) = engine {
        steps.job_read(
            quality::source_engine::STATEMENT.into(),
            trino::source_engine(source, native)?,
            Expect::Rows {
                columns: vec![text("engine_id"), text("label")],
                max_rows: ENGINE_ROWS,
            },
        );
        steps.source_reads_last();
    }
    Ok(job.bundle(steps))
}

#[cfg(test)]
mod tests {
    use super::*;
    use quality::bundle::RunAs;

    #[test]
    fn a_listing_reads_the_sources_catalog_as_its_user() {
        let job = Job {
            run: "0b9c6a1e-0000-4000-8000-000000000041",
            kind: "tables",
            dataset: None,
            cut: None,
            attempt: 1,
            run_seq: None,
            catalog_commit: None,
        };
        let b = tables(&job, "core", &["pg_catalog"], false, None).unwrap();
        assert_eq!(b.statements.len(), 1);
        assert!(b.well_formed());
        let s = &b.statements[0];
        assert_eq!(
            (s.id.as_str(), s.run_as, s.reads_source),
            (LISTING, RunAs::Job, true)
        );
        assert!(s.sql.starts_with(
            "SELECT table_schema, table_name, column_name, data_type, is_nullable FROM \"src_core\".\"information_schema\".\"columns\""
        ));
        assert!(s
            .sql
            .contains("NOT IN ('information_schema', 'pg_catalog')"));
        assert!(s.sql.contains(
            "AND lower(table_name) NOT IN ('mschange_tracking_history', 'systranschemas')"
        ));
        assert!(
            tables(&job, "x\"y", &[], false, None).is_err()
                || tables(&job, "x\u{0}", &[], false, None).is_err()
        );
        // Decision 0108: a SQL Server source's own listing names its login's databases.
        let ms = tables(
            &job,
            "sqlserver_transaccional",
            &["sys"],
            true,
            Some(quality::source_engine::SQLSERVER),
        )
        .unwrap();
        assert!(ms.well_formed());
        let d = &ms.statements[1];
        assert_eq!(
            (d.id.as_str(), d.run_as, d.reads_source),
            (DATABASES, RunAs::Job, true)
        );
        assert!(d
            .sql
            .contains("\"src_sqlserver_transaccional\".\"system\".\"query\""));
        assert!(d.sql.contains("HAS_DBACCESS(name) = 1"));
        // Which engine it reaches, last, through its own catalog.
        assert_eq!(ms.statements.len(), 3);
        let e = &ms.statements[2];
        assert_eq!(
            (e.id.as_str(), e.run_as, e.reads_source),
            (quality::source_engine::STATEMENT, RunAs::Job, true)
        );
        assert!(e.sql.starts_with(
            "SELECT CAST(engine_id AS varchar) AS engine_id, CAST(label AS varchar) AS label FROM TABLE(\"src_sqlserver_transaccional\".\"system\".\"query\"(query => 'SELECT CAST(CONCAT(@@SERVERNAME, N''|''"
        ));
    }
}

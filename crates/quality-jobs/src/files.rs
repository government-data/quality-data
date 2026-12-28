//! A files dataset's `extract` (decision 0114, point 6): the rows of the
//! cut's converted files (the `convert` step before it picked and wrote
//! them, by their objects' paths) into bronze, provenance included, and
//! their rejects into the dataset's rejects' table beside bronze. A retry
//! first removes its own earlier attempt's rows of both. The last
//! statement reads bronze's columns back, as every extract's does.

use quality::bundle::{Bundle, Expect};
use quality_rules_trino as trino;
use quality_rules_trino::{Cut, TablePath};

use crate::extract::MAX_COLUMNS;
use crate::steps::Steps;
use crate::{CompileError, Job};

/// The dataset's rejects' table: bronze's namespace, `<table>_rejects`.
#[must_use]
pub fn rejects_table(bronze: &TablePath) -> TablePath {
    TablePath {
        table: format!("{}_rejects", bronze.table),
        ..bronze.clone()
    }
}

/// What a files extract reads and writes.
#[derive(Debug, Clone)]
pub struct FilesExtractInput<'a> {
    /// `src_<source>.<series>.<part>`.
    pub source: TablePath,
    pub bronze: TablePath,
    /// The mapped columns and the provenance, with their listed types.
    pub columns: &'a [(String, String)],
    /// The mapped source columns, as bronze names them.
    pub rejected: &'a [&'a str],
    /// The cut's converted files, `s3://` paths.
    pub paths: &'a [String],
    /// Their rejects' files.
    pub reject_paths: &'a [String],
}

/// The bundle.
pub fn extract_files(job: &Job<'_>, input: &FilesExtractInput<'_>) -> Result<Bundle, CompileError> {
    let dataset = job.dataset()?;
    let cut =
        Cut::parse(job.cut.ok_or(CompileError::Incomplete("cut"))?).map_err(trino::Error::from)?;
    let rejects = rejects_table(&input.bronze);
    let source_rejects = TablePath {
        table: format!("{}{}", input.source.table, trino::REJECTS),
        ..input.source.clone()
    };
    let mut steps = Steps::default();
    steps.count_then_delete(
        "counts",
        trino::run_counts(dataset, job.run)?,
        trino::delete_run_counts(dataset, job.run)?,
    );
    let earlier = trino::load_rows(&input.bronze, &cut, job.run)?;
    let after = steps.bare_count(dataset, job.run, "earlier_load", &earlier)?;
    steps.delete_after(
        "earlier_load".into(),
        trino::delete_load(&input.bronze, &cut, job.run)?,
        after,
    );
    // An empty DELETE fails its commit on the lake: only after a count.
    let earlier = trino::load_rows(&rejects, &cut, job.run)?;
    let after = steps.bare_count(dataset, job.run, "earlier_rejects", &earlier)?;
    steps.delete_after(
        "earlier_rejects".into(),
        trino::delete_load(&rejects, &cut, job.run)?,
        after,
    );
    let at = (&cut, job.run);
    steps.insert(
        "load".into(),
        trino::extract_files(&input.bronze, &input.source, input.columns, at, input.paths)?,
    );
    steps.insert(
        "rejects".into(),
        trino::insert_rejects(
            &rejects,
            &source_rejects,
            input.rejected,
            at,
            input.reject_paths,
        )?,
    );
    steps.watch_count(
        quality::load_watch::LOADED,
        trino::load_count(&input.bronze, &cut, job.run)?,
    );
    steps.watch_count(
        quality::load_watch::REJECTED,
        trino::load_count(&rejects, &cut, job.run)?,
    );
    steps.job_read(
        "bronze_columns".into(),
        trino::table_columns(&input.bronze)?,
        Expect::Rows {
            columns: vec![
                ("column_name".into(), "varchar".into()),
                ("data_type".into(), "varchar".into()),
            ],
            max_rows: MAX_COLUMNS,
        },
    );
    Ok(job.bundle(steps))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(catalog: &str, ns: &str, table: &str) -> TablePath {
        TablePath {
            catalog: catalog.into(),
            namespace: ns.into(),
            table: table.into(),
        }
    }

    #[test]
    fn a_files_extract_loads_the_cut_s_files_and_their_rejects() {
        let columns = [
            ("valor".to_string(), "decimal(38,2)".to_string()),
            ("_file".to_string(), "varchar".to_string()),
        ];
        let paths = vec!["s3://qd-lake/quality/landing/e/d/conv/m/m/a-b.parquet".to_string()];
        let reject_paths =
            vec!["s3://qd-lake/quality/landing/e/d/rejects/m/m/a-b.parquet".to_string()];
        let input = FilesExtractInput {
            source: path("src_e", "m", "m"),
            bronze: path("lake", "movs_bronze", "movs"),
            columns: &columns,
            rejected: &["valor"],
            paths: &paths,
            reject_paths: &reject_paths,
        };
        let job = Job {
            run: "0b9c6a1e-0000-4000-8000-000000000071",
            kind: "extract",
            dataset: Some("movs"),
            cut: Some("2026-12-20"),
            attempt: 1,
            run_seq: None,
            catalog_commit: None,
        };
        let b = extract_files(&job, &input).unwrap();
        assert!(b.well_formed(), "{b:#?}");
        let ids: Vec<&str> = b.statements.iter().map(|s| s.id.as_str()).collect();
        assert!(ids.ends_with(&[
            "earlier_rejects",
            "load",
            "rejects",
            "loaded_rows",
            "rejected_rows",
            "bronze_columns"
        ]));
        let load = b.statements.iter().find(|s| s.id == "load").unwrap();
        assert!(load
            .sql
            .contains("FROM \"src_e\".\"m\".\"m\" WHERE \"$path\" IN"));
        assert!(!load.reads_source, "a file source has no secret");
        let rejects = b.statements.iter().find(|s| s.id == "rejects").unwrap();
        assert!(rejects
            .sql
            .starts_with("INSERT INTO \"lake\".\"movs_bronze\".\"movs_rejects\""));
        assert!(rejects.sql.contains("FROM \"src_e\".\"m\".\"m__rejects\""));
    }
}

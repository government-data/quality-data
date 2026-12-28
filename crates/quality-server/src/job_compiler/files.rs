//! A files dataset's extract (decision 0114, point 6): the mapped columns
//! and the provenance of the files the cut's `convert` step picked, read
//! from `src_<source>.<series>.<part>` by their objects' paths, with their
//! rejects. Any other source's extract is the one of ruling 67.

use quality::bundle::Bundle;
use quality::bundle_api::CompileRefused;
use quality::job_inputs::{as_in_bronze, bronze_columns, source_columns};
use quality_jobs::{FilesExtractInput, Job};
use quality_rules_trino::PROVENANCE_COLUMNS;

use super::{columns, database, facts, lake, refused, TrinoJobs};

impl TrinoJobs {
    /// An extract: of a files source's part, or of a database's table.
    pub(super) async fn extract_any(&self, j: Job<'_>) -> Result<Bundle, CompileRefused> {
        let dataset = j.dataset.ok_or(CompileRefused("job_incomplete"))?;
        let (mapping, _) = self.mapping(dataset).await?;
        let from = mapping
            .from
            .as_ref()
            .ok_or(CompileRefused("mapping_has_no_source"))?;
        if self.driver(&from.value.source).await?.as_deref() == Some(quality::source::FILES.id) {
            return self.extract_files(j).await;
        }
        self.extract(j).await
    }

    async fn extract_files(&self, j: Job<'_>) -> Result<Bundle, CompileRefused> {
        let dataset = j.dataset.ok_or(CompileRefused("job_incomplete"))?;
        let cut = j.cut.ok_or(CompileRefused("job_incomplete"))?;
        let (mapping, commit) = self.mapping(dataset).await?;
        let from = mapping
            .from
            .as_ref()
            .ok_or(CompileRefused("mapping_has_no_source"))?;
        let listed = source_columns(&self.pool, &mapping).await.map_err(facts)?;
        let bronze = bronze_columns(&self.pool, dataset).await.map_err(facts)?;
        let listed = as_in_bronze(listed, &bronze);
        let rejected = quality_rules_trino::mapped_columns(&mapping, &listed);
        let rejected: Vec<&str> = rejected.iter().map(String::as_str).collect();
        let mut cols = columns::mapped(&mapping, listed.clone());
        cols.extend(
            listed
                .into_iter()
                .filter(|(n, _)| PROVENANCE_COLUMNS.iter().any(|(p, _)| p == n)),
        );
        let source = self.source_table(&from.value).await?;
        let (src, table) = (&from.value.source, &from.value.table);
        quality::source_catalog::record_origin(&self.pool, dataset, cut, src, table)
            .await
            .map_err(database)?;
        // The files this load reads, recorded under its run (the rows'
        // `_load`): what later cuts read across (decision 0114, amended
        // 2026-12-21). No day is recorded: a file's rows carry any dates.
        let (paths, reject_paths) = self.picked(dataset, cut, j.run).await?;
        let (bronze_ns, bronze_table) = quality::layers::bronze(&mapping);
        let j = Job {
            catalog_commit: Some(&commit),
            ..j
        };
        let input = FilesExtractInput {
            source,
            bronze: lake(bronze_ns, bronze_table),
            columns: &cols,
            rejected: &rejected,
            paths: &paths,
            reject_paths: &reject_paths,
        };
        quality_jobs::extract_files(&j, &input).map_err(refused)
    }

    /// The cut's picked files and their rejects, as Trino's `$path`s,
    /// recorded as read by the load `run` (none: an incremental cut with no
    /// new file loads no row).
    async fn picked(
        &self,
        dataset: &str,
        cut: &str,
        run: &str,
    ) -> Result<(Vec<String>, Vec<String>), CompileRefused> {
        let day: chrono::NaiveDate = cut.parse().map_err(|_| CompileRefused("job_incomplete"))?;
        let rows = quality::files_convert::record_load(&self.pool, (dataset, day, run))
            .await
            .map_err(database)?;
        let url = |k: &str| format!("s3://{}/{k}", quality::lake::WAREHOUSE);
        let paths = rows.iter().map(|(k, _)| url(k)).collect();
        let rejects = rows
            .iter()
            .filter_map(|(_, r)| r.as_deref().map(url))
            .collect();
        Ok((paths, rejects))
    }
}

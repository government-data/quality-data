//! A `maintain` compiled for Trino (decision 0090, point 6.5; rulings 122
//! to 125): a dataset's, from its mapping's two tables at the catalog's
//! `main`, or gold's for a job with no dataset, each with what
//! PostgreSQL says to do.

use quality::bundle::Bundle;
use quality::bundle_api::CompileRefused;
use quality_jobs::{Job, MaintainInput};

use super::{facts, lake, refused, TrinoJobs};

impl TrinoJobs {
    pub(super) async fn maintain(&self, j: Job<'_>) -> Result<Bundle, CompileRefused> {
        let found = quality::maintain_run::facts(&self.pool, j.dataset)
            .await
            .map_err(facts)?;
        let Some(dataset) = j.dataset else {
            let buckets = quality::dataset_buckets::catalogs(&self.pool)
                .await
                .map_err(super::database)?;
            return quality_jobs::maintain_gold(&j, &found, &buckets).map_err(refused);
        };
        let (mapping, commit) = self.mapping(dataset).await?;
        // The loads its load strategy no longer reads go as superseded
        // ones do (decision 0109).
        let mut found = found;
        for retired in quality::maintain_run::retired(&self.pool, dataset, &mapping)
            .await
            .map_err(facts)?
        {
            if !found.superseded.contains(&retired) {
                found.superseded.push(retired);
            }
        }
        let (bronze_ns, bronze_table) = quality::layers::bronze(&mapping);
        // A dataset without silver keeps bronze only (decision 0061, point 2).
        let silver = quality::layers::silver(&mapping).map(|(ns, t)| lake(ns, t));
        let j = Job {
            catalog_commit: Some(&commit),
            ..j
        };
        let input = MaintainInput {
            bronze: lake(bronze_ns, bronze_table),
            silver,
            facts: &found,
        };
        quality_jobs::maintain(&j, &input).map_err(refused)
    }
}

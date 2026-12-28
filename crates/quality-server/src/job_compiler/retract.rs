//! A `retract` compiled for Trino (decision 0090, point 4): of a cut, with
//! a new `run_seq`; of a whole dataset (decision 0113), only while it is
//! deleted: mapped on `main` again, its new rows stay (`dataset_mapped`).

use quality::bundle::Bundle;
use quality::bundle_api::CompileRefused;
use quality_jobs::{Job, RetractInput};

use super::{database, next_run_seq, refused, TrinoJobs};

impl TrinoJobs {
    pub(super) async fn retract(&self, mut j: Job<'_>) -> Result<Bundle, CompileRefused> {
        if j.cut.is_some() {
            j.run_seq = Some(next_run_seq(&self.pool).await.map_err(database)?);
        } else {
            self.still_deleted(j.dataset).await?;
        }
        quality_jobs::retract(&j, &RetractInput).map_err(refused)
    }

    async fn still_deleted(&self, dataset: Option<&str>) -> Result<(), CompileRefused> {
        let dataset = dataset.ok_or(CompileRefused("job_incomplete"))?;
        let catalog = self
            .catalog
            .as_deref()
            .ok_or(CompileRefused("catalog_not_configured"))?;
        match catalog.snapshot(dataset).await {
            Ok(None) => Ok(()),
            Ok(Some(_)) => Err(CompileRefused("dataset_mapped")),
            Err(e) => {
                tracing::error!("job compile: retract: {e}");
                Err(CompileRefused("catalog_unavailable"))
            }
        }
    }
}

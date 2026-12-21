//! A `catalog` compiled for Trino (decision 0090, point 7.5; the ruling of
//! 2026-12-01 on gap A): the source's catalog made as the source is saved
//! now, or only dropped when it is gone or Trino does not read it.

use quality::bundle::Bundle;
use quality::bundle_api::{CompileRefused, JobRequest};
use quality_jobs::{CatalogInput, Job};

use super::{database, refused, TrinoJobs};

impl TrinoJobs {
    pub(super) async fn catalog(
        &self,
        j: Job<'_>,
        job: &JobRequest,
    ) -> Result<Bundle, CompileRefused> {
        let source = job
            .source
            .as_deref()
            .ok_or(CompileRefused("job_incomplete"))?;
        let wanted = quality::source_catalog::wanted(&self.pool, source)
            .await
            .map_err(database)?;
        let input = wanted.as_ref().and_then(|w| {
            Some(CatalogInput {
                connector: quality::source_kind::kind(&w.driver)?.connector(),
                connection_url: &w.connection_url,
            })
        });
        quality_jobs::catalog(&j, source, input).map_err(refused)
    }
}

//! A `derive` compiled for Trino (decision 0090, points 2 and 5.3): a
//! cut's silver from its accepted bronze load, by the mapping at the
//! catalog's `main`, each column's class from the source's listing. A
//! dataset without silver (decision 0061, point 2) has no derive.

use std::collections::BTreeMap;

use quality::bundle::Bundle;
use quality::bundle_api::{CompileRefused, JobRequest};
use quality::job_inputs::{accepted_load, as_in_bronze, bronze_columns, source_columns};
use quality_jobs::{DeriveInput, Job};

use super::{facts, lake, refused, TrinoJobs};

impl TrinoJobs {
    pub(super) async fn derive(
        &self,
        j: Job<'_>,
        job: &JobRequest,
    ) -> Result<Bundle, CompileRefused> {
        let (Some(dataset), Some(cut)) = (j.dataset, job.cut) else {
            return Err(CompileRefused("job_incomplete"));
        };
        let (mapping, commit) = self.mapping(dataset).await?;
        let (silver_ns, silver_table) =
            quality::layers::silver(&mapping).ok_or(CompileRefused("no_silver"))?;
        let load = accepted_load(&self.pool, dataset, cut)
            .await
            .map_err(facts)?
            .ok_or(CompileRefused("no_load"))?;
        let listed = source_columns(&self.pool, &mapping).await.map_err(facts)?;
        let bronze = bronze_columns(&self.pool, dataset).await.map_err(facts)?;
        let bronze_types: BTreeMap<String, String> = as_in_bronze(listed, &bronze)
            .into_iter()
            .map(|(n, t)| (n, quality_rules_trino::bronze_type(&t).0))
            .collect();
        let (bronze_ns, bronze_table) = quality::layers::bronze(&mapping);
        let j = Job {
            catalog_commit: Some(&commit),
            ..j
        };
        let input = DeriveInput {
            mapping: &mapping,
            bronze: lake(bronze_ns, bronze_table),
            silver: lake(silver_ns, silver_table),
            load: &load,
            bronze_types: &bronze_types,
        };
        quality_jobs::derive(&j, &input).map_err(refused)
    }
}

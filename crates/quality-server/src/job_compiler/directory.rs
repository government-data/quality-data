//! A `directory` compiled for Trino (decision 0098, ruling 8): the
//! advisors' directory read for the core by a step of its own, with the
//! same facts an evaluate reads (the catalog's `main`, the cut's accepted
//! load).

use std::collections::BTreeMap;

use quality::bundle::Bundle;
use quality::bundle_api::{CompileRefused, JobRequest};
use quality::job_inputs::{evaluate_facts, source_columns};
use quality_jobs::{DirectoryInput, Job};

use super::{facts, lake, refused, TrinoJobs};

impl TrinoJobs {
    pub(super) async fn directory(
        &self,
        j: Job<'_>,
        job: &JobRequest,
    ) -> Result<Bundle, CompileRefused> {
        let (Some(dataset), Some(cut)) = (j.dataset, job.cut) else {
            return Err(CompileRefused("job_incomplete"));
        };
        let catalog = self
            .catalog
            .as_deref()
            .ok_or(CompileRefused("catalog_not_configured"))?;
        let f = evaluate_facts(&self.pool, catalog, dataset, cut)
            .await
            .map_err(facts)?;
        let silver = quality::layers::silver(&f.mapping).map(|(ns, t)| lake(ns, t));
        let bronze_types: BTreeMap<String, String> = match silver {
            Some(_) => BTreeMap::new(),
            None => source_columns(&self.pool, &f.mapping)
                .await
                .map_err(facts)?
                .into_iter()
                .map(|(n, t)| (n, quality_rules_trino::bronze_type(&t).0))
                .collect(),
        };
        let (bronze_ns, bronze_table) = quality::layers::bronze(&f.mapping);
        let j = Job {
            catalog_commit: Some(&f.commit),
            ..j
        };
        let pieces = super::pieces_of(f.across.as_ref())?;
        let input = DirectoryInput {
            mapping: &f.mapping,
            silver,
            bronze: lake(bronze_ns, bronze_table),
            load: f.load.as_deref(),
            across: super::window_of(f.across.as_ref(), pieces.as_deref()),
            bronze_types: &bronze_types,
        };
        quality_jobs::directory(&j, &input).map_err(refused)
    }
}

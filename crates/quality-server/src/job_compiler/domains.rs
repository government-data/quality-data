//! A `domains` compiled for Trino (decision 0097): the cut's distinct
//! e-mail domains of the values the approved `domain_resolves` rules
//! check, with the same facts an evaluate reads (the catalog's `main`, the
//! cut's accepted load).

use std::collections::BTreeMap;

use quality::bundle::Bundle;
use quality::bundle_api::{CompileRefused, JobRequest};
use quality::job_inputs::{evaluate_facts, source_columns};
use quality_jobs::{DomainsInput, Job};

use super::{facts, lake, refused, TrinoJobs};

/// How long a domain checked with an answer is not checked again when
/// `QD_DOMAINS_FRESH_DAYS` is not set.
const FRESH_DAYS: u32 = 7;

fn fresh_days() -> u32 {
    std::env::var("QD_DOMAINS_FRESH_DAYS")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|d| (1..=365).contains(d))
        .unwrap_or(FRESH_DAYS)
}

impl TrinoJobs {
    pub(super) async fn domains(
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
        let input = DomainsInput {
            mapping: &f.mapping,
            rules: &f.rules,
            tables: &f.tables,
            silver,
            bronze: lake(bronze_ns, bronze_table),
            load: f.load.as_deref(),
            across: super::window_of(f.across.as_ref(), pieces.as_deref()),
            bronze_types: &bronze_types,
            fresh_days: fresh_days(),
        };
        quality_jobs::domains(&j, &input).map_err(refused)
    }
}

//! A map form's key check compiled for Trino (decision 0111): a mapped
//! dataset's on its cut's silver, pinned (a `test_rule` run), a new
//! table's on its source (a `records` run), counts only.

use quality::bundle::Bundle;
use quality::bundle_api::{CompileRefused, JobRequest};
use quality_jobs::Job;

use super::{facts, lake, pieces_of, refused, window_of, TrinoJobs};

impl TrinoJobs {
    /// The run, when it is a map form's key check (decision 0111).
    pub(super) async fn key_check(
        &self,
        j: &Job<'_>,
    ) -> Result<Option<quality::map_form::key_check::KeyCheckJob>, CompileRefused> {
        quality::map_form::key_check::job_of(&self.pool, j.run)
            .await
            .map_err(facts)
    }

    /// A key check: a mapped dataset's on its cut's silver, a new
    /// table's on its source (decision 0111).
    pub(super) async fn compile_key_check(
        &self,
        j: Job<'_>,
        job: &JobRequest,
        check: quality::map_form::key_check::KeyCheckJob,
    ) -> Result<Bundle, CompileRefused> {
        use quality::map_form::key_check::{parts_mapping, KeyCheckJob};
        match check {
            KeyCheckJob::Silver { dataset, cut, key } => {
                let day = cut.format("%Y-%m-%d").to_string();
                if job.kind != "test_rule"
                    || j.dataset != Some(dataset.as_str())
                    || j.cut != Some(day.as_str())
                {
                    return Err(CompileRefused("job_incomplete"));
                }
                let (mapping, commit) = self.mapping(&dataset).await?;
                if key.iter().any(|k| !mapping.fields.contains_key(k)) {
                    return Err(CompileRefused("key_field_gone"));
                }
                let (ns, table) =
                    quality::layers::silver(&mapping).ok_or(CompileRefused("no_silver"))?;
                let load = quality::job_inputs::cut_load(&self.pool, &dataset, cut)
                    .await
                    .map_err(facts)?
                    .ok_or(CompileRefused("no_cut"))?;
                let across = quality::job_inputs::across_of(&self.pool, &mapping, &dataset, cut)
                    .await
                    .map_err(facts)?;
                let pieces = pieces_of(across.as_ref())?;
                let j = Job {
                    catalog_commit: Some(&commit),
                    ..j
                };
                let input = quality_jobs::KeyCheckSilverInput {
                    mapping: &mapping,
                    silver: lake(ns, table),
                    load: load.as_deref(),
                    across: window_of(across.as_ref(), pieces.as_deref()),
                    key: &key,
                };
                quality_jobs::key_check_silver(&j, &input).map_err(refused)
            }
            KeyCheckJob::Source {
                map,
                source,
                key,
                parts,
            } => {
                if job.kind != "records" || job.source.as_deref() != Some(source.as_str()) {
                    return Err(CompileRefused("job_incomplete"));
                }
                let m = quality::map_run::job_of(&self.pool, &map.to_string())
                    .await
                    .map_err(facts)?;
                if m.source != source {
                    return Err(CompileRefused("job_incomplete"));
                }
                let mapping = parts_mapping(&m.dataset, &parts)
                    .map_err(|_| CompileRefused("page_invalid"))?;
                if parts.iter().any(|p| {
                    !m.columns
                        .iter()
                        .any(|c| quality::mapping::same_name(&p.column, &c.name))
                }) {
                    return Err(CompileRefused("table_not_listed"));
                }
                let fields: Vec<String> = parts.iter().map(|p| p.field.clone()).collect();
                if fields.len() != key.len() {
                    return Err(CompileRefused("job_incomplete"));
                }
                let types: Vec<(String, String)> = m
                    .columns
                    .iter()
                    .map(|c| (c.name.clone(), c.data_type.clone()))
                    .collect();
                let input = quality_jobs::KeyCheckSourceInput {
                    source: &m.source,
                    schema: &m.schema,
                    table: &m.name,
                    mapping: &mapping,
                    key: &fields,
                    types: &types,
                };
                quality_jobs::key_check_source(&j, &input).map_err(refused)
            }
        }
    }
}

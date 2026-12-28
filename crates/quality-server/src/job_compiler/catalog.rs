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
        if wanted
            .as_ref()
            .is_some_and(|w| w.driver == quality::source::FILES.id)
        {
            return self.files_catalog(&j, source).await;
        }
        let input = wanted.as_ref().and_then(|w| {
            Some(CatalogInput {
                connector: quality::source_kind::kind(&w.driver)?.connector(),
                connection_url: &w.connection_url,
            })
        });
        quality_jobs::catalog(&j, source, input).map_err(refused)
    }

    /// A files source's catalog: Hive over its metastore, a table per
    /// saved part over its converted folder (decision 0114, point 1).
    async fn files_catalog(&self, j: &Job<'_>, source: &str) -> Result<Bundle, CompileRefused> {
        use quality::files::{metastore_of, part_prefix, rejects_prefix};
        use quality::lake::WAREHOUSE;
        let saved = quality::files_layouts::saved(&self.pool, source)
            .await
            .map_err(database)?;
        let mut owned = Vec::with_capacity(saved.len());
        for s in &saved {
            let Ok(layout) = serde_json::from_value::<quality_files::Layout>(s.layout.clone())
            else {
                tracing::warn!(
                    source,
                    series = s.series,
                    part = s.part,
                    "a layout does not read"
                );
                continue;
            };
            owned.push((
                s,
                quality::files_layouts::listing(&layout),
                format!(
                    "s3://{WAREHOUSE}/{}",
                    part_prefix(source, &s.folder, &s.series, &s.part)
                ),
                format!(
                    "s3://{WAREHOUSE}/{}",
                    rejects_prefix(source, &s.folder, &s.series, &s.part)
                ),
            ));
        }
        let parts: Vec<quality_rules_trino::FilesPart<'_>> = owned
            .iter()
            .map(
                |(s, columns, location, rejects)| quality_rules_trino::FilesPart {
                    series: &s.series,
                    part: &s.part,
                    columns,
                    location,
                    rejects_location: rejects,
                },
            )
            .collect();
        let metastore = format!("s3://{WAREHOUSE}/{}", metastore_of(source));
        quality_jobs::catalog_files(j, source, &metastore, &parts).map_err(refused)
    }
}

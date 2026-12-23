//! Layers per bucket in the job compiler (decision 0114, amendment of
//! 2026-12-22, later): which kinds are moved to their datasets' buckets,
//! where a dataset's bucket is recorded, and gold's install with the
//! layers buckets.

use quality::bundle::Bundle;
use quality::bundle_api::CompileRefused;
use quality_jobs::Job;

use super::{database, refused, TrinoJobs};

/// The kinds whose bundle is not moved: gold's install (it makes each
/// bucket's catalogs itself), gold's `maintain` (each dataset's rows
/// optimized in its bucket already) and the console (a person's own SQL,
/// which names its catalogs).
pub(super) fn stays_in_place(kind: &str, has_dataset: bool) -> bool {
    kind == quality::bundle::INSTALL || kind == "query" || (kind == "maintain" && !has_dataset)
}

impl TrinoJobs {
    /// Where `dataset` lives, recorded from its mapping at its first
    /// `prepare`; another bucket than recorded, one whose catalogs no
    /// install made, or not its files source's bucket, refused.
    pub(super) async fn record_bucket(&self, dataset: &str) -> Result<(), CompileRefused> {
        let (mapping, _) = self.mapping(dataset).await?;
        if let Err(e) = quality::dataset_buckets::may_map(&self.pool, &mapping)
            .await
            .map_err(database)?
        {
            tracing::warn!(dataset, error = e.code(), "a dataset's bucket refused");
            return Err(CompileRefused(e.code()));
        }
        match quality::dataset_buckets::record(&self.pool, dataset, mapping.bucket.as_deref(), None)
            .await
            .map_err(database)?
        {
            Ok(()) => Ok(()),
            Err(e) => Err(CompileRefused(e.code())),
        }
    }

    /// Gold's install, with the layers buckets its parameters name, each
    /// one's catalogs made again only when something of theirs changed
    /// since the last install done.
    pub(super) async fn install(&self, j: Job<'_>) -> Result<Bundle, CompileRefused> {
        use quality::layers_install::{of_parameters, recreate};
        let (this, last) = quality::gold_install::layers_of(&self.pool, j.run)
            .await
            .map_err(database)?;
        let (now, catalogs) = of_parameters(&this);
        let last = last.map(|p| of_parameters(&p));
        let layers: Vec<quality_jobs::LayersBucket> = recreate(
            &now,
            &catalogs,
            last.as_ref().map(|(b, c)| (b.as_slice(), c.as_str())),
        )
        .into_iter()
        .map(|(bucket, recreate)| quality_jobs::LayersBucket { bucket, recreate })
        .collect();
        quality_jobs::install(&j, &layers).map_err(refused)
    }
}

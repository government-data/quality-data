//! Where each dataset's layers live (decision 0114, layers per bucket):
//! `quality.dataset_buckets`, one row per dataset in a layers bucket (no
//! row: `qd-lake`). Shell over [`crate::layers_bucket`]: the first map or
//! prepare records the bucket the mapping names; a later one naming
//! another is refused (`bucket_fixed`, ruling 3); a dataset deleted for good
//! frees its name.

use std::collections::BTreeMap;

use sqlx::PgPool;

use crate::layers_bucket::{BucketRefused, Catalogs, PLATFORM};

/// Every dataset in a layers bucket, and that bucket.
pub async fn all(pool: &PgPool) -> Result<BTreeMap<String, String>, sqlx::Error> {
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT dataset, bucket FROM quality.dataset_buckets")
            .fetch_all(pool)
            .await?;
    Ok(rows.into_iter().collect())
}

/// Every dataset in a layers bucket, and its catalogs (a bucket whose name
/// could not hold layers is left out: never written so).
pub async fn catalogs(pool: &PgPool) -> Result<BTreeMap<String, Catalogs>, sqlx::Error> {
    Ok(all(pool)
        .await?
        .into_iter()
        .filter_map(|(d, b)| Catalogs::of(Some(&b)).map(|c| (d, c)))
        .collect())
}

/// The layers bucket `dataset` lives in, if it has a row (`None`: `qd-lake`
/// or not mapped yet).
pub async fn of(pool: &PgPool, dataset: &str) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT bucket FROM quality.dataset_buckets WHERE dataset = $1")
        .bind(dataset)
        .fetch_optional(pool)
        .await
}

/// Records that `dataset`'s layers are in `bucket` (`None` or `qd-lake`:
/// the platform's, no row) unless it lives elsewhere already: a dataset
/// with no row that already has layers (a `prepare` done) is in `qd-lake`
/// and keeps it. `Err(Fixed)` when the bucket differs from where it is.
pub async fn record(
    pool: &PgPool,
    dataset: &str,
    bucket: Option<&str>,
    by: Option<&str>,
) -> Result<Result<(), BucketRefused>, sqlx::Error> {
    let asked = bucket.filter(|b| *b != PLATFORM);
    let was = of(pool, dataset).await?;
    let existed = was.is_none() && asked.is_some() && has_layers(pool, dataset).await?;
    match (was.as_deref(), asked) {
        (Some(w), Some(a)) if w == a => return Ok(Ok(())),
        (Some(_), _) => return Ok(Err(BucketRefused::Fixed)),
        (None, None) => return Ok(Ok(())),
        (None, Some(_)) if existed => return Ok(Err(BucketRefused::Fixed)),
        (None, Some(_)) => {}
    }
    let inserted = sqlx::query(
        "INSERT INTO quality.dataset_buckets (dataset, bucket, chosen_by) VALUES ($1, $2, $3) \
         ON CONFLICT (dataset) DO NOTHING",
    )
    .bind(dataset)
    .bind(asked)
    .bind(by)
    .execute(pool)
    .await?
    .rows_affected();
    if inserted == 0 && of(pool, dataset).await?.as_deref() != asked {
        return Ok(Err(BucketRefused::Fixed));
    }
    // A bucket whose leftovers were deleted is taken back: gold's install
    // makes its gold again (crate::bucket_leftovers).
    if let Some(b) = asked {
        crate::bucket_leftovers::take_back(pool, b).await?;
    }
    Ok(Ok(()))
}

/// The cuts that went past `prepare` (their dataset's layer schemas
/// exist): evaluating, done, or failed at a later step. `prepare` is a
/// chain's step, run by the orchestrator, never a row of `quality.jobs`.
pub const CUTS_WITH_LAYERS: &str = "SELECT dataset FROM quality.cuts \
     WHERE state IN ('evaluating', 'done') \
        OR (state = 'failed' AND coalesce(failed_step, 'prepare') <> 'prepare')";

/// Whether `dataset` has layers already: a cut of it went past `prepare`
/// ([`CUTS_WITH_LAYERS`]).
pub async fn has_layers(pool: &PgPool, dataset: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(&format!(
        "SELECT EXISTS (SELECT 1 FROM ({CUTS_WITH_LAYERS}) c WHERE c.dataset = $1)"
    ))
    .bind(dataset)
    .fetch_one(pool)
    .await
}

/// The dataset's row removed (deleted for good: its name is free).
pub async fn forget(pool: &PgPool, dataset: &str) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM quality.dataset_buckets WHERE dataset = $1")
        .bind(dataset)
        .execute(pool)
        .await?;
    Ok(())
}

/// The data bucket a files source reads its raw files from (its location
/// `lake`), if any: a dataset of it maps only into that bucket (ruling 5).
pub async fn location_of(pool: &PgPool, source: &str) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT fields->>'bucket' FROM quality.sources \
          WHERE name = $1 AND driver = 'files' AND fields->>'location' = 'lake'",
    )
    .bind(source)
    .fetch_optional(pool)
    .await
    .map(Option::flatten)
}

/// Whether the first prepare of `mapping`'s dataset would be refused only
/// because gold's last install done did not make the catalogs of the
/// layers bucket it names yet (a bucket marked minutes ago): the dataset
/// lives nowhere yet, the bucket's name may hold layers and no install
/// done lists it. A cut opened then waits for the next install
/// ([`crate::chain_starts`]) instead of failing `bucket_not_layers`.
pub async fn awaits_install(
    pool: &PgPool,
    mapping: &crate::mapping::Mapping,
) -> Result<bool, sqlx::Error> {
    let Some(bucket) = mapping.bucket.as_deref().filter(|b| *b != PLATFORM) else {
        return Ok(false);
    };
    if !crate::layers_bucket::may_hold_layers(bucket) {
        return Ok(false);
    }
    let dataset = &mapping.dataset.value;
    if of(pool, dataset).await?.is_some() || has_layers(pool, dataset).await? {
        return Ok(false);
    }
    let layers = crate::gold_install::installed_layers(pool).await?;
    Ok(!layers.iter().any(|l| l == bucket))
}

/// Whether `mapping` may put its dataset's layers where it says
/// ([`crate::layers_bucket::may_choose`]): against where the dataset lives
/// already, its files source's bucket and the buckets whose catalogs the
/// last install done made.
pub async fn may_map(
    pool: &PgPool,
    mapping: &crate::mapping::Mapping,
) -> Result<Result<(), BucketRefused>, sqlx::Error> {
    let dataset = &mapping.dataset.value;
    let fixed = match of(pool, dataset).await? {
        Some(b) => Some(Some(b)),
        None if has_layers(pool, dataset).await? => Some(None),
        None => None,
    };
    let location = match &mapping.from {
        Some(from) => location_of(pool, &from.value.source).await?,
        None => None,
    };
    let layers = crate::gold_install::installed_layers(pool).await?;
    Ok(crate::layers_bucket::may_choose(
        mapping.bucket.as_deref(),
        fixed.as_ref().map(|f| f.as_deref()),
        location.as_deref(),
        &layers,
    ))
}

/// The warehouse a layer namespace (`<d>_bronze`, `<d>_silver`) is in: its
/// dataset's bucket, else `qd-lake`.
pub async fn warehouse_of(pool: &PgPool, namespace: &str) -> Result<String, sqlx::Error> {
    let dataset = namespace
        .strip_suffix("_bronze")
        .or_else(|| namespace.strip_suffix("_silver"));
    Ok(match dataset {
        Some(d) if !d.is_empty() => of(pool, d).await?,
        _ => None,
    }
    .unwrap_or_else(|| PLATFORM.to_string()))
}

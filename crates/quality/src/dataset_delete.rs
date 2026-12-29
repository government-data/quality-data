//! Deleting a mapped table (decision 0113), what PostgreSQL holds of it.
//! Two modes:
//!
//! - `keep` (to map it again): its schedules are switched off, its cuts,
//!   results and lake data stay; the deletion records `main`'s commit
//!   before it, from which a restore writes the same mapping and rules back
//!   ([`kept`], [`restored`]).
//! - `all` (for good): its rows go, here and in the lake; its gold rows by
//!   a `retract` job of the dataset, queued again until done
//!   ([`retry_gold`]); until then its job users keep their grants
//!   ([`gold_pending`]).
//!
//! What refuses a deletion ([`blocked`]): a cut of it running, another
//! dataset's rules reading it (`references:`, the owners' dashboard
//! included), an approved campaign covering it.

use serde::Serialize;
use sqlx::{PgPool, Postgres, Transaction};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::catalog::Catalog;

/// The job kind that removes a dataset's rows from gold.
pub const RETRACT: &str = "retract";

/// The most times a deleted dataset's gold rows are tried to be removed.
pub const GOLD_TRIES: i64 = 12;

/// The longest wait, in minutes, before a failed removal is tried again.
pub const GOLD_BACKOFF_MAX_MINUTES: u32 = 60;

/// How a dataset is deleted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "lowercase")]
#[schema(as = DeleteMode)]
pub enum Mode {
    /// Off `main` and no more cuts; rules, metadata, history and lake data
    /// kept, to map it again.
    Keep,
    /// Everything, for good.
    All,
}

impl Mode {
    /// As the table and the audit write it.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Keep => "keep",
            Self::All => "all",
        }
    }
}

/// Why a deletion is refused, and by whom.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Blocked {
    /// A cut of it is extracting or evaluating.
    Running,
    /// These datasets' rules read it.
    Referenced(Vec<String>),
    /// These approved campaigns cover it.
    Campaigns(Vec<String>),
}

/// The datasets on `main` whose rules read `dataset` (`references:`, which
/// the owners' dashboard link reuses), by name: as the job grants read
/// them, any rules file, compiled or not.
pub async fn readers(catalog: &dyn Catalog, dataset: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for m in catalog.mappings().await? {
        if m.dataset == dataset {
            continue;
        }
        let Some(snapshot) = catalog.snapshot(&m.dataset).await? else {
            continue;
        };
        let reads = snapshot
            .rules
            .iter()
            .filter_map(|r| quality_rules::parse(&r.yaml).ok())
            .any(|f| f.references.values().any(|r| r.dataset.value == dataset));
        if reads {
            out.push(m.dataset);
        }
    }
    Ok(out)
}

/// Why `dataset` may not be deleted now, if anything.
pub async fn blocked(
    pool: &PgPool,
    catalog: &dyn Catalog,
    dataset: &str,
) -> Result<Option<Blocked>, String> {
    let running: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM quality.cuts
                         WHERE dataset = $1 AND state IN ('extracting', 'evaluating'))",
    )
    .bind(dataset)
    .fetch_one(pool)
    .await
    .map_err(|e| e.to_string())?;
    if running {
        return Ok(Some(Blocked::Running));
    }
    let readers = readers(catalog, dataset).await?;
    if !readers.is_empty() {
        return Ok(Some(Blocked::Referenced(readers)));
    }
    let campaigns: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM quality.campaigns
          WHERE state = 'approved' AND $1 = ANY (datasets) ORDER BY name",
    )
    .bind(dataset)
    .fetch_all(pool)
    .await
    .map_err(|e| e.to_string())?;
    if !campaigns.is_empty() {
        return Ok(Some(Blocked::Campaigns(campaigns)));
    }
    Ok(None)
}

/// A `keep` deletion's rows: its schedules switched off and the deletion
/// recorded with `main`'s commit `commit`. Its id.
pub async fn keep(
    tx: &mut Transaction<'_, Postgres>,
    dataset: &str,
    commit: &str,
    by: &str,
) -> Result<Uuid, sqlx::Error> {
    let schedules: Vec<Uuid> = sqlx::query_scalar(
        "UPDATE quality.schedules SET enabled = false
          WHERE dataset = $1 AND enabled RETURNING id",
    )
    .bind(dataset)
    .fetch_all(&mut **tx)
    .await?;
    sqlx::query_scalar(
        "INSERT INTO quality.dataset_deletions (dataset, mode, catalog_commit, schedules, deleted_by)
         VALUES ($1, 'keep', $2, $3, $4) RETURNING id",
    )
    .bind(dataset)
    .bind(commit)
    .bind(&schedules)
    .bind(by)
    .fetch_one(&mut **tx)
    .await
}

/// What an `all` deletion removes from PostgreSQL, in order: the results
/// (their detail rows go with `run_summary`), the cuts, the schedules and
/// their fires, the loads' state, the SLAs, the campaigns' numbers of it,
/// the map's samples, its loads watched, and its jobs but those running,
/// with their bundles, reports and chains.
const ALL_ROWS: [&str; 20] = [
    "DELETE FROM quality.run_summary WHERE dataset = $1",
    "DELETE FROM quality.cuts WHERE dataset = $1",
    "DELETE FROM quality.schedule_fires
      WHERE schedule IN (SELECT id FROM quality.schedules WHERE dataset = $1)",
    "DELETE FROM quality.schedules WHERE dataset = $1",
    "DELETE FROM quality.cut_origins WHERE dataset = $1",
    "DELETE FROM quality.load_ranges WHERE dataset = $1",
    "DELETE FROM quality.load_fingerprints WHERE dataset = $1",
    "DELETE FROM quality.load_corrections WHERE dataset = $1",
    "DELETE FROM quality.load_versions WHERE dataset = $1",
    "DELETE FROM quality.source_versions WHERE dataset = $1",
    "DELETE FROM quality.remediation_slas WHERE dataset = $1",
    "DELETE FROM quality.campaign_progress WHERE dataset = $1",
    "DELETE FROM quality.map_samples WHERE dataset = $1",
    "DELETE FROM quality.bundle_refusals WHERE dataset = $1",
    "DELETE FROM quality.reference_refusals WHERE dataset = $1",
    // Its loads watched (decision 0115), and its series' baselines no
    // other dataset's loads feed (their anomalies go with the loads).
    "WITH gone AS (DELETE FROM quality.load_observations WHERE dataset = $1
                    RETURNING source, source_table),
          series AS (SELECT DISTINCT source, source_table FROM gone
                      WHERE NOT EXISTS (SELECT 1 FROM quality.load_observations o
                                         WHERE o.source = gone.source
                                           AND o.source_table = gone.source_table
                                           AND o.dataset <> $1)),
          b AS (DELETE FROM quality.load_baselines l USING series s
                 WHERE l.source = s.source AND l.source_table = s.source_table)
     DELETE FROM quality.load_measure_baselines l USING series s
      WHERE l.source = s.source AND l.source_table = s.source_table",
    "DELETE FROM quality.job_reports
      WHERE run IN (SELECT run FROM quality.job_bundles WHERE dataset = $1)",
    "DELETE FROM quality.job_bundles WHERE dataset = $1",
    "DELETE FROM quality.chain_starts
      WHERE job IN (SELECT id FROM quality.jobs WHERE dataset = $1 AND state <> 'running')",
    "DELETE FROM quality.jobs WHERE dataset = $1 AND state <> 'running'",
];

/// An `all` deletion's rows: everything of it in PostgreSQL gone, the
/// deletion recorded and its gold's removal queued. The deletion's id.
pub async fn all(
    tx: &mut Transaction<'_, Postgres>,
    dataset: &str,
    by: &str,
) -> Result<Uuid, sqlx::Error> {
    for sql in ALL_ROWS {
        sqlx::query(sql).bind(dataset).execute(&mut **tx).await?;
    }
    let id = sqlx::query_scalar(
        "INSERT INTO quality.dataset_deletions (dataset, mode, deleted_by)
         VALUES ($1, 'all', $2) RETURNING id",
    )
    .bind(dataset)
    .bind(by)
    .fetch_one(&mut **tx)
    .await?;
    crate::firing::queue_job(tx, RETRACT, Some(dataset), &serde_json::json!({})).await?;
    // Its tables go from the lake: one made again with the same columns
    // prepares them again (the orchestrator forgets its prepare).
    crate::setup_forgets::ask(&mut **tx, &crate::setup_forgets::dataset_key(dataset)).await?;
    Ok(id)
}

/// A dataset's newest deletion, as the explorer shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct DeletionOut {
    pub dataset: String,
    pub mode: Mode,
    #[schema(value_type = String, format = DateTime)]
    pub deleted_at: chrono::DateTime<chrono::Utc>,
    pub deleted_by: Option<String>,
    /// `kept` (a restore may write it back), `restored`, `removing` (its
    /// gold rows not gone yet), `removed`, or `failed` (every try failed).
    pub state: String,
    /// The kept rules files, for a `kept` one.
    pub rules_files: Vec<String>,
    /// The kept mapping's fields, for a `kept` one.
    pub fields: usize,
}

/// A deletion as recorded.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Deletion {
    pub id: Uuid,
    pub dataset: String,
    pub mode: String,
    pub catalog_commit: Option<String>,
    pub schedules: Vec<Uuid>,
    pub deleted_by: Option<String>,
    pub deleted_at: chrono::DateTime<chrono::Utc>,
    pub restored_at: Option<chrono::DateTime<chrono::Utc>>,
    pub gold_done_at: Option<chrono::DateTime<chrono::Utc>>,
}

/// `dataset`'s newest deletion, if any.
pub async fn newest(pool: &PgPool, dataset: &str) -> Result<Option<Deletion>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, dataset, mode, catalog_commit, schedules, deleted_by, deleted_at,
                restored_at, gold_done_at
           FROM quality.dataset_deletions WHERE dataset = $1
          ORDER BY deleted_at DESC LIMIT 1",
    )
    .bind(dataset)
    .fetch_optional(pool)
    .await
}

/// An `all` deletion's state: `removed`, `removing` or `failed`, by its
/// `retract` jobs since it.
pub async fn gold_state(pool: &PgPool, d: &Deletion) -> Result<&'static str, sqlx::Error> {
    if d.gold_done_at.is_some() {
        return Ok("removed");
    }
    let (done, open, failed): (bool, bool, i64) = sqlx::query_as(
        "SELECT coalesce(bool_or(state = 'done'), false),
                coalesce(bool_or(state IN ('queued', 'running')), false),
                count(*) FILTER (WHERE state = 'failed')
           FROM quality.jobs
          WHERE kind = $1 AND dataset = $2 AND created_at >= $3",
    )
    .bind(RETRACT)
    .bind(&d.dataset)
    .bind(d.deleted_at)
    .fetch_one(pool)
    .await?;
    Ok(if done {
        "removed"
    } else if open || failed < GOLD_TRIES {
        "removing"
    } else {
        "failed"
    })
}

/// The kept files of a `keep` deletion `d`, from `main` at its commit.
pub async fn kept(
    catalog: &dyn Catalog,
    d: &Deletion,
) -> Result<Option<crate::catalog::CatalogSnapshot>, String> {
    let (Some(commit), "keep", None) = (&d.catalog_commit, d.mode.as_str(), d.restored_at) else {
        return Ok(None);
    };
    catalog.snapshot_at(&d.dataset, commit).await
}

/// A `keep` deletion `d` written back: its schedules switched on again, its
/// open map proposals put aside.
pub async fn restored(
    tx: &mut Transaction<'_, Postgres>,
    d: &Deletion,
    by: &str,
) -> Result<(), sqlx::Error> {
    // The proposals of mapping it again are put aside, as a discard does:
    // restored, the dataset no longer waits for one.
    sqlx::query(
        "INSERT INTO quality.map_discards (job, discarded_by)
         SELECT s.job, $2 FROM quality.map_samples s JOIN quality.jobs j ON j.id = s.job
          WHERE j.kind = 'map' AND j.dataset = $1 AND s.published_at IS NULL
         ON CONFLICT (job) DO NOTHING",
    )
    .bind(&d.dataset)
    .bind(by)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "DELETE FROM quality.map_samples s USING quality.jobs j
          WHERE j.id = s.job AND j.kind = 'map' AND j.dataset = $1 AND s.published_at IS NULL",
    )
    .bind(&d.dataset)
    .execute(&mut **tx)
    .await?;
    let (id, schedules) = (d.id, &d.schedules);
    sqlx::query("UPDATE quality.schedules SET enabled = true WHERE id = ANY ($1)")
        .bind(schedules)
        .execute(&mut **tx)
        .await?;
    sqlx::query("UPDATE quality.dataset_deletions SET restored_at = now() WHERE id = $1")
        .bind(id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// The datasets deleted for good whose gold rows are not gone yet: their
/// job users keep their grants until then (the `retract` runs as the
/// dataset's rules user).
pub async fn gold_pending(pool: &PgPool) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT dataset FROM quality.dataset_deletions
          WHERE mode = 'all' AND gold_done_at IS NULL
            AND deleted_at > now() - interval '2 days'
          ORDER BY dataset",
    )
    .fetch_all(pool)
    .await
}

/// Settles the `all` deletions whose `retract` is done: marked done, and
/// their datasets out of their buckets (as [`retry_gold`] does each
/// minute), so what reads the buckets' datasets right after a deletion
/// (`crate::bucket_leftovers`) sees it as the deletion's state says
/// (`removed`), not a minute later.
pub async fn settle(pool: &PgPool) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    settle_in(&mut tx).await?;
    tx.commit().await
}

/// [`settle`] inside `tx`, under the deletions' lock: one server at a
/// time; a second waits here and then sees the jobs.
async fn settle_in(tx: &mut sqlx::Transaction<'_, sqlx::Postgres>) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('quality.dataset_deletions'))")
        .execute(&mut **tx)
        .await?;
    sqlx::query(
        "UPDATE quality.dataset_deletions d SET gold_done_at = now()
          WHERE d.mode = 'all' AND d.gold_done_at IS NULL
            AND EXISTS (SELECT 1 FROM quality.jobs j
                         WHERE j.kind = $1 AND j.dataset = d.dataset
                           AND j.created_at >= d.deleted_at AND j.state = 'done')",
    )
    .bind(RETRACT)
    .execute(&mut **tx)
    .await?;
    // Its gold rows gone, a dataset deleted for good leaves its bucket: its
    // name may be mapped again anywhere (decision 0114, layers per bucket).
    sqlx::query(
        "DELETE FROM quality.dataset_buckets b USING quality.dataset_deletions d
          WHERE d.dataset = b.dataset AND d.mode = 'all' AND d.gold_done_at IS NOT NULL
            AND b.chosen_at < d.deleted_at",
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Marks done the `all` deletions whose `retract` is done, and queues the
/// removal again for those whose last one failed: 1, 2, 4… minutes after
/// it, at most [`GOLD_BACKOFF_MAX_MINUTES`], until [`GOLD_TRIES`] failed.
/// Removing twice is harmless (counted, then deleted). The jobs queued.
pub async fn retry_gold(pool: &PgPool) -> Result<Vec<Uuid>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    settle_in(&mut tx).await?;
    let due: Vec<String> = sqlx::query_scalar(
        "WITH d AS (
             SELECT DISTINCT ON (dataset) dataset, deleted_at
               FROM quality.dataset_deletions
              WHERE mode = 'all' AND gold_done_at IS NULL
              ORDER BY dataset, deleted_at DESC),
         f AS (
             SELECT d.dataset,
                    count(*) FILTER (WHERE j.state = 'failed') AS failed,
                    bool_or(j.state <> 'failed') AS covered,
                    max(coalesce(j.finished_at, j.created_at))
                        FILTER (WHERE j.state = 'failed') AS last
               FROM d JOIN quality.jobs j
                 ON j.kind = $1 AND j.dataset = d.dataset AND j.created_at >= d.deleted_at
              GROUP BY d.dataset)
         SELECT dataset FROM f
          WHERE NOT covered AND failed < $2
            AND now() >= last
                + least(power(2, least(failed - 1, 10)), $3) * interval '1 minute'
          ORDER BY 1",
    )
    .bind(RETRACT)
    .bind(GOLD_TRIES)
    .bind(f64::from(GOLD_BACKOFF_MAX_MINUTES))
    .fetch_all(&mut *tx)
    .await?;
    let mut queued = Vec::with_capacity(due.len());
    for dataset in due {
        queued.push(
            crate::firing::queue_job(&mut tx, RETRACT, Some(&dataset), &serde_json::json!({}))
                .await?,
        );
    }
    tx.commit().await?;
    Ok(queued)
}

//! Queuing a campaign's notifications (decision 0098, rulings 5 and 6):
//! each occasion due (its start, a digest, the reminder, or a cut
//! evaluated while it runs) is queued once by its key, with one delivery
//! per targeted owner: queued for those it can reach, `not_notified`
//! with why for the others, so none is skipped silently.

use chrono::{DateTime, Duration, NaiveDate, Utc};
use sqlx::PgPool;

use super::progress;
use super::schedule::{cut_key, Occasion};
use super::store::{self, Stored};
use super::targets::targets;

/// A cut's notification waits this long, so the campaign's other
/// datasets evaluated at the same cut are in it too.
pub const CUT_DELAY: Duration = Duration::minutes(30);

/// Queues `occasion` (`key`) of `c` to leave from `at`; whether it was new.
pub async fn queue(
    pool: &PgPool,
    c: &Stored,
    occasion: Occasion,
    key: &str,
    at: DateTime<Utc>,
) -> Result<bool, sqlx::Error> {
    let all = targets(pool, &c.campaign.owners).await?;
    let mut tx = pool.begin().await?;
    let new = sqlx::query(
        "INSERT INTO quality.campaign_sends (campaign, key, occasion) VALUES ($1, $2, $3) \
         ON CONFLICT DO NOTHING",
    )
    .bind(c.id)
    .bind(key)
    .bind(occasion.as_str())
    .execute(&mut *tx)
    .await?
    .rows_affected()
        == 1;
    if !new {
        return Ok(false);
    }
    for t in &all {
        let (state, reason) = match &t.reach {
            Ok(_) => ("queued", None),
            Err(why) => ("not_notified", Some(why.as_str())),
        };
        sqlx::query(
            "INSERT INTO quality.campaign_deliveries (campaign, key, owner, advisor, state, \
             reason, next_try) VALUES ($1, $2, $3, $3, $4, $5, $6)",
        )
        .bind(c.id)
        .bind(key)
        .bind(&t.owner)
        .bind(state)
        .bind(reason)
        .bind(at)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(true)
}

/// The approved campaigns that have not ended two days ago (each one's
/// schedule says, in its timezone, whether it still runs).
async fn open(pool: &PgPool, now: DateTime<Utc>) -> Result<Vec<Stored>, sqlx::Error> {
    let since = (now - Duration::days(2)).date_naive();
    store::approved_since(pool, since).await
}

/// Queues every notification due at `now`; how many.
pub async fn queue_due(pool: &PgPool, now: DateTime<Utc>) -> Result<usize, sqlx::Error> {
    let mut queued = 0;
    for c in open(pool, now).await? {
        let Some(approved_at) = c.approved_at else {
            continue;
        };
        let s = &c.campaign;
        for due in s.schedule.due(s.starts_on, s.ends_on, approved_at, now) {
            if queue(pool, &c, due.occasion, &due.key, now).await? {
                queued += 1;
                if due.occasion == Occasion::Start {
                    progress_at_start(pool, &c).await?;
                }
            }
        }
    }
    Ok(queued)
}

/// How long a start's e-mail waits for its numbers (the jobs
/// [`progress_at_start`] queued); then it leaves with what there is.
pub const PROGRESS_WAIT: Duration = Duration::minutes(30);

/// At a campaign's start, each of its datasets already evaluated but
/// without its numbers in it (its cuts ran before the campaign started)
/// gets a `campaign_progress` job at its newest evaluated cut, so the
/// start's e-mail carries them; how many it queued.
pub async fn progress_at_start(pool: &PgPool, c: &Stored) -> Result<usize, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let mut queued = 0;
    for dataset in &c.campaign.datasets {
        let cut: Option<NaiveDate> =
            sqlx::query_scalar("SELECT max(cut) FROM quality.run_summary WHERE dataset = $1")
                .bind(dataset)
                .fetch_one(&mut *tx)
                .await?;
        let Some(cut) = cut else {
            continue;
        };
        let has: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM quality.campaign_progress \
             WHERE campaign = $1 AND dataset = $2)",
        )
        .bind(c.id)
        .bind(dataset)
        .fetch_one(&mut *tx)
        .await?;
        if has {
            continue;
        }
        let parameters = serde_json::json!({
            "cut": cut.format("%Y-%m-%d").to_string(),
            "campaign": c.id.to_string(),
        });
        crate::firing::queue_job(&mut tx, progress::JOB_KIND, Some(dataset), &parameters).await?;
        queued += 1;
    }
    tx.commit().await?;
    if queued > 0 {
        tracing::info!(campaign = %c.id, queued, "campaign numbers asked at its start");
    }
    Ok(queued)
}

/// Whether a `campaign_progress` job [`progress_at_start`] queued for
/// `campaign` is still under way and younger than [`PROGRESS_WAIT`].
pub async fn progress_pending(pool: &PgPool, campaign: uuid::Uuid) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM quality.jobs WHERE kind = $1 \
         AND parameters->>'campaign' = $2 AND state IN ('queued', 'running') \
         AND created_at > now() - make_interval(mins => $3))",
    )
    .bind(progress::JOB_KIND)
    .bind(campaign.to_string())
    .bind(i32::try_from(PROGRESS_WAIT.num_minutes()).unwrap_or(30))
    .fetch_one(pool)
    .await
}

/// After `dataset`'s cut `cut` was evaluated: each running campaign over
/// it that notifies after each cut queues that cut's notification, once
/// for all its datasets; how many.
pub async fn queue_cut(
    pool: &PgPool,
    dataset: &str,
    cut: NaiveDate,
    now: DateTime<Utc>,
) -> Result<usize, sqlx::Error> {
    let mut queued = 0;
    for c in open(pool, now).await? {
        let s = &c.campaign;
        let today = s.schedule.today(now);
        let running = s.starts_on <= today && today <= s.ends_on;
        if !running || !s.schedule.after_cut || !s.datasets.iter().any(|d| d == dataset) {
            continue;
        }
        if queue(pool, &c, Occasion::Cut, &cut_key(cut), now + CUT_DELAY).await? {
            queued += 1;
        }
    }
    Ok(queued)
}

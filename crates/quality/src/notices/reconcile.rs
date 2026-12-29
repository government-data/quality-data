//! One round of the bell: what every producer wants now, against what the
//! core was told (`quality.notifications_sent`). A body whose digest is
//! the one told is not sent again; a removable notification no longer
//! wanted is removed; a call that fails is left untold, so the next round
//! sends it again. The call is best effort: nothing else waits for it.

use std::collections::{HashMap, HashSet};

use async_trait::async_trait;
use serde_json::Value;
use sqlx::PgPool;

use super::{digest, read, Notice};

/// What the core answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BellError {
    /// The core has no notifications (no feature `notifications`).
    Missing,
    /// The core refused the body (its words): sending it again is useless.
    Refused(String),
    /// No answer: worth trying again.
    Down(String),
}

/// The port to the core's `PUT/DELETE /v1/notifications/{key}`.
#[async_trait]
pub trait Bell: Send + Sync {
    async fn put(&self, key: &str, body: &Value) -> Result<(), BellError>;
    async fn remove(&self, key: &str) -> Result<(), BellError>;
}

/// What a round did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Round {
    pub sent: usize,
    pub removed: usize,
    pub failed: usize,
    /// The core has no notifications: the caller waits before the next.
    pub missing: bool,
}

/// A row of `notifications_sent`.
struct Told {
    digest: String,
    removable: bool,
}

/// Everything quality wants in the bell now, one per key (a fire that
/// waits wins over an older cut of the same day).
pub async fn wanted(
    pool: &PgPool,
    told: &HashMap<String, Option<String>>,
) -> Result<Vec<Notice>, sqlx::Error> {
    let mut out: Vec<Notice> = Vec::new();
    out.extend(
        read::cuts(pool, told)
            .await?
            .iter()
            .filter_map(super::cut::notice),
    );
    for w in read::waits_only(pool).await? {
        if let Some(n) = super::cut::notice(&w) {
            out.retain(|o| o.key != n.key);
            out.push(n);
        }
    }
    out.extend(
        read::listings_failed(pool)
            .await?
            .iter()
            .map(super::files::listing),
    );
    out.extend(
        read::changed_files(pool)
            .await?
            .iter()
            .filter_map(super::files::changed),
    );
    out.extend(
        read::checks_failed(pool)
            .await?
            .iter()
            .filter_map(super::files::checks_failed),
    );
    out.extend(
        read::source_deletions(pool)
            .await?
            .iter()
            .map(super::ops::source_deletion),
    );
    out.extend(
        read::dataset_deletions(pool)
            .await?
            .iter()
            .map(super::ops::dataset_deletion),
    );
    out.extend(read::releases(pool).await?.iter().map(super::ops::release));
    out.extend(
        read::load_series(pool)
            .await?
            .iter()
            .filter_map(super::loads::load),
    );
    out.extend(
        super::engines::read(pool)
            .await?
            .iter()
            .map(super::engines::same_engine),
    );
    out.extend(
        read::campaign_sends(pool)
            .await?
            .iter()
            .filter_map(super::ops::campaign_send),
    );
    let mut keys = HashSet::new();
    out.retain(|n| keys.insert(n.key.clone()));
    Ok(out)
}

/// One round: sends what changed, removes what went.
pub async fn round(pool: &PgPool, bell: &dyn Bell) -> Result<Round, sqlx::Error> {
    read::forget_stale_waits(pool).await?;
    let rows: Vec<(String, String, Option<String>, bool)> =
        sqlx::query_as("SELECT key, digest, version, removable FROM quality.notifications_sent")
            .fetch_all(pool)
            .await?;
    let versions: HashMap<String, Option<String>> = rows
        .iter()
        .map(|(k, _, v, _)| (k.clone(), v.clone()))
        .collect();
    let told: HashMap<String, Told> = rows
        .into_iter()
        .map(|(k, digest, _, removable)| (k, Told { digest, removable }))
        .collect();
    let wanted = wanted(pool, &versions).await?;
    let mut done = Round::default();
    let wanted_keys: HashSet<&str> = wanted.iter().map(|n| n.key.as_str()).collect();
    for n in &wanted {
        let d = digest(&n.body);
        if told.get(&n.key).is_some_and(|t| t.digest == d) {
            continue;
        }
        match bell.put(&n.key, &n.body).await {
            Ok(()) => {
                keep(pool, n, &d).await?;
                done.sent += 1;
            }
            Err(BellError::Missing) => {
                done.missing = true;
                return Ok(done);
            }
            Err(BellError::Refused(why)) => {
                // A core without "all of" audiences: told the older one.
                if let Some(older) = super::older_audience(&n.body["audience"]) {
                    let mut body = n.body.clone();
                    body["audience"] = older;
                    if bell.put(&n.key, &body).await.is_ok() {
                        keep(pool, n, &d).await?;
                        done.sent += 1;
                        continue;
                    }
                }
                // Not sent again until the body changes.
                tracing::warn!(key = n.key, why, "the bell refused a notification");
                keep(pool, n, &d).await?;
                done.failed += 1;
            }
            Err(BellError::Down(why)) => {
                tracing::warn!(
                    key = n.key,
                    why,
                    "the bell was not told: tried again next round"
                );
                done.failed += 1;
                return Ok(done);
            }
        }
    }
    for (key, t) in &told {
        if wanted_keys.contains(key.as_str()) || !t.removable {
            continue;
        }
        match bell.remove(key).await {
            Ok(()) => {
                forget(pool, key).await?;
                done.removed += 1;
            }
            Err(BellError::Missing) => {
                done.missing = true;
                return Ok(done);
            }
            Err(BellError::Refused(why)) => {
                tracing::warn!(key, why, "the bell refused a removal");
                forget(pool, key).await?;
            }
            Err(BellError::Down(why)) => {
                tracing::warn!(key, why, "the bell was not told of a removal: next round");
                done.failed += 1;
                return Ok(done);
            }
        }
    }
    // What the core forgot by its retention (3 days): forgotten here too.
    sqlx::query(
        "DELETE FROM quality.notifications_sent
          WHERE NOT removable AND sent_at < now() - interval '4 days'",
    )
    .execute(pool)
    .await?;
    Ok(done)
}

async fn keep(pool: &PgPool, n: &Notice, digest: &str) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO quality.notifications_sent (key, digest, version, removable)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT (key) DO UPDATE SET digest = EXCLUDED.digest, version = EXCLUDED.version,
                removable = EXCLUDED.removable, sent_at = now()",
    )
    .bind(&n.key)
    .bind(digest)
    .bind(&n.version)
    .bind(n.removable)
    .execute(pool)
    .await?;
    Ok(())
}

async fn forget(pool: &PgPool, key: &str) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM quality.notifications_sent WHERE key = $1")
        .bind(key)
        .execute(pool)
        .await?;
    Ok(())
}

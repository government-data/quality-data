//! Gold installed by the core (decision 0090, step 14; the ruling of
//! 2026-12-01 on gap B): an `install` job, compiled and signed by the core
//! and run by a job runner as `qd-admin`, makes gold's schemas, tables and
//! views and writes the findings key. The core has no Trino client.
//!
//! - **When**: at the core's start and whenever the query engine's version
//!   changes. The engine is the module that provides the `sql-query`
//!   capability; the core never names it. The install is due for
//!   `<module>@<version>/<compiler>` until a job of that version ends done,
//!   which is the record that gold is installed for it. One queued or
//!   running within its hour is not queued again. While its installs fail
//!   it backs off: the next is queued 1, 2, 4… minutes after the last
//!   failure, at most 30, counting the failures of that version since the
//!   last install done (so a success or a new version starts again at 1).
//! - **The findings key**: 32 random bytes, generated here once and kept
//!   sealed with the installation's key. It reaches only an `install` run,
//!   through the run's secrets channel, never in a bundle or a log.

use rand::RngCore;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use crate::firing::queue_job;
use crate::source_store::Sealer;

/// The job's kind.
pub const KIND: &str = crate::bundle::INSTALL;

/// The layers of `run`'s install and of the last install done before it
/// (none when there was none): what [`crate::layers_install::recreate`]
/// compares.
pub async fn layers_of(
    pool: &PgPool,
    run: &str,
) -> Result<(serde_json::Value, Option<serde_json::Value>), sqlx::Error> {
    let Ok(id) = Uuid::parse_str(run) else {
        return Ok((json!({}), None));
    };
    let this: Option<serde_json::Value> =
        sqlx::query_scalar("SELECT parameters FROM quality.jobs WHERE id = $1 AND kind = $2")
            .bind(id)
            .bind(KIND)
            .fetch_optional(pool)
            .await?;
    let last: Option<serde_json::Value> = sqlx::query_scalar(
        "SELECT parameters FROM quality.jobs WHERE kind = $1 AND state = 'done' AND id <> $2 \
         ORDER BY coalesce(finished_at, created_at) DESC LIMIT 1",
    )
    .bind(KIND)
    .bind(id)
    .fetch_optional(pool)
    .await?;
    Ok((this.unwrap_or_else(|| json!({})), last))
}

/// The layers buckets whose catalogs and gold the last install done made
/// (decision 0114, layers per bucket): a dataset may live only in one.
pub async fn installed_layers(pool: &PgPool) -> Result<Vec<String>, sqlx::Error> {
    let last: Option<serde_json::Value> = sqlx::query_scalar(
        "SELECT parameters FROM quality.jobs WHERE kind = $1 AND state = 'done' \
         ORDER BY coalesce(finished_at, created_at) DESC LIMIT 1",
    )
    .bind(KIND)
    .fetch_optional(pool)
    .await?;
    Ok(last
        .map(|p| crate::layers_install::of_parameters(&p).0)
        .unwrap_or_default()
        .into_iter()
        .map(|l| l.bucket)
        .collect())
}

/// The longest wait, in minutes, before a failed install is tried again.
pub const BACKOFF_MAX_MINUTES: u32 = 30;

/// The name the findings key goes by on the run's secrets channel.
pub const FINDINGS_KEY: &str = "findings_key";

/// What gold is installed for: the query engine's module and version, and
/// the compiler that writes gold's statements.
pub fn version(module: &str, module_version: &str, compiler: &str) -> String {
    format!("{module}@{module_version}/{compiler}")
}

/// Queues gold's install for `version` unless the last install done was
/// for it, or one is queued or running within its hour; the job queued, if
/// any. Only the last done counts: going back to an earlier set of layers
/// buckets (a retired bucket left out again, 2026-12-26) installs again.
/// `layers`, the layers buckets' parameters
/// ([`crate::layers_install::parameters`]), go beside the version.
pub async fn queue_if_due(
    pool: &PgPool,
    version: &str,
    layers: &serde_json::Value,
) -> Result<Option<Uuid>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    // One core queues at a time; a second waits here and then sees the job.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('quality.install'))")
        .execute(&mut *tx)
        .await?;
    let covered: bool = sqlx::query_scalar(
        "WITH failed AS (
             SELECT count(*) AS n, max(coalesce(finished_at, created_at)) AS last
               FROM quality.jobs
              WHERE kind = $1 AND parameters->>'version' = $2 AND state = 'failed'
                AND created_at > coalesce(
                    (SELECT max(created_at) FROM quality.jobs WHERE kind = $1 AND state = 'done'),
                    '-infinity'))
         SELECT coalesce((SELECT parameters->>'version' = $2 FROM quality.jobs
                            WHERE kind = $1 AND state = 'done'
                            ORDER BY coalesce(finished_at, created_at) DESC LIMIT 1), false)
             OR EXISTS (SELECT 1 FROM quality.jobs
                 WHERE kind = $1 AND parameters->>'version' = $2
                   AND state IN ('queued', 'running')
                   AND created_at > now() - interval '1 hour')
             OR (SELECT n > 0 AND now() < last
                        + least(power(2, least(n - 1, 5)), $3) * interval '1 minute'
                   FROM failed)",
    )
    .bind(KIND)
    .bind(version)
    .bind(f64::from(BACKOFF_MAX_MINUTES))
    .fetch_one(&mut *tx)
    .await?;
    if covered {
        return Ok(None);
    }
    let mut parameters = json!({ "version": version });
    if let (Some(p), Some(l)) = (parameters.as_object_mut(), layers.as_object()) {
        p.extend(l.clone());
    }
    let job = queue_job(&mut tx, KIND, None, &parameters).await?;
    tx.commit().await?;
    Ok(Some(job))
}

/// Whether gold was ever installed (an install job ended done): its
/// schemas and tables exist. Until then a cut's jobs, which write gold's
/// counts and charts, would fail on a schema not found: on a fresh install
/// the first installs can fail while the lake joins, and a cut opened
/// meanwhile waits for one done ([`crate::chain_starts`], a schedule's
/// fire) or is refused as `gold_not_installed` (the job compiler).
pub async fn installed(pool: &PgPool) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM quality.jobs WHERE kind = $1 AND state = 'done')",
    )
    .bind(KIND)
    .fetch_one(pool)
    .await
}

/// The job kinds that read or write gold, refused until [`installed`].
pub const NEEDS_GOLD: &[&str] = &[
    "prepare",
    "extract",
    crate::bundle::FINGERPRINT,
    "derive",
    crate::bundle::DOMAINS,
    crate::bundle::DIRECTORY,
    "evaluate",
    "backfill",
    "maintain",
    "retract",
    "slas",
    "test_rule",
    crate::campaigns::progress::JOB_KIND,
];

/// The findings key as 64 lower-case hex digits: the one kept, or a new
/// one generated and kept sealed now.
pub async fn findings_key(pool: &PgPool, sealer: &dyn Sealer) -> Result<String, String> {
    let kept = |sealed: String| -> Result<String, String> {
        let key = sealer.open(&sealed)?;
        is_key(&key)
            .then_some(key)
            .ok_or_else(|| "the kept findings key is not 32 bytes of hex".to_string())
    };
    let found: Option<String> = sqlx::query_scalar("SELECT sealed FROM quality.findings_keys")
        .fetch_optional(pool)
        .await
        .map_err(|e| e.to_string())?;
    if let Some(sealed) = found {
        return kept(sealed);
    }
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    let key: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    // Two at once: the first kept wins, and both read it back.
    sqlx::query("INSERT INTO quality.findings_keys (sealed) VALUES ($1) ON CONFLICT DO NOTHING")
        .bind(sealer.seal(&key)?)
        .execute(pool)
        .await
        .map_err(|e| e.to_string())?;
    let sealed: String = sqlx::query_scalar("SELECT sealed FROM quality.findings_keys")
        .fetch_one(pool)
        .await
        .map_err(|e| e.to_string())?;
    kept(sealed)
}

fn is_key(key: &str) -> bool {
    crate::bundle::PlaceholderType::Key.takes(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_version_names_the_engine_and_the_compiler() {
        assert_eq!(
            version("engine-trino", "0.1.4", "quality-jobs 0.1.0"),
            "engine-trino@0.1.4/quality-jobs 0.1.0"
        );
        assert!(is_key(&"ab".repeat(32)));
        assert!(!is_key(&"AB".repeat(32)) && !is_key("ab"));
    }
}

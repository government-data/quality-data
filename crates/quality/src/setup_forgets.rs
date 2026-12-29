//! Setups the orchestrator is asked to forget (decision 0090, point 2;
//! ruling 66). The orchestrator skips a setup step whose fingerprint it
//! last saw succeed; once what the step made is gone (a dataset's lake
//! tables deleted, a source's Trino catalog dropped), a dataset or source
//! made again with the same columns or properties would skip it and fail
//! on what is missing. So such a deletion [`ask`]s, and [`pending`] ones
//! are sent to `POST …/internal/setups/forget` until taken ([`done`]); a
//! setup done there after it was asked (made again since) is kept.

use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use sqlx::{PgExecutor, PgPool};

/// The setup key of `dataset`'s prepare
/// ([`crate::schedules_api::cut_steps`]).
#[must_use]
pub fn dataset_key(dataset: &str) -> String {
    format!("dataset:{dataset}")
}

/// The setup key of the catalog `key`'s `catalog` step
/// ([`crate::source_catalog::setup_step`]).
#[must_use]
pub fn source_key(key: &str) -> String {
    format!("source:{key}")
}

/// The dataset whose bronze or silver `namespace` is, if it is one.
#[must_use]
pub fn dataset_of_namespace(namespace: &str) -> Option<&str> {
    namespace
        .strip_suffix("_bronze")
        .or_else(|| namespace.strip_suffix("_silver"))
        .filter(|d| !d.is_empty())
}

/// Asks for `key` to be forgotten (again, if it was before).
pub async fn ask<'e>(db: impl PgExecutor<'e>, key: &str) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO quality.setup_forgets (key) VALUES ($1)
         ON CONFLICT (key) DO UPDATE SET asked_at = now(), done_at = NULL",
    )
    .bind(key)
    .execute(db)
    .await?;
    Ok(())
}

/// Asks for each of `keys`, logging what could not be asked: the deletion
/// it follows is done, and the chain's prepare check covers a miss
/// ([`crate::prepare_check`]).
pub async fn ask_all(pool: &PgPool, keys: &[String]) {
    for key in keys {
        if let Err(e) = ask(pool, key).await {
            tracing::warn!(setup = key, "a setup not asked to be forgotten: {e}");
        }
    }
}

/// The setups still to forget, with when each was asked, oldest first.
pub async fn pending(pool: &PgPool) -> Result<Vec<(String, DateTime<Utc>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT key, asked_at FROM quality.setup_forgets WHERE done_at IS NULL
          ORDER BY asked_at LIMIT 1000",
    )
    .fetch_all(pool)
    .await
}

/// The orchestrator's body for `pending`.
#[must_use]
pub fn body(pending: &[(String, DateTime<Utc>)]) -> Value {
    let setups: Vec<Value> = pending
        .iter()
        .map(|(key, at)| json!({ "key": key, "before": at.to_rfc3339() }))
        .collect();
    json!({ "setups": setups })
}

/// Marks `sent` done, each only if it was not asked again since.
pub async fn done(pool: &PgPool, sent: &[(String, DateTime<Utc>)]) -> Result<(), sqlx::Error> {
    if sent.is_empty() {
        return Ok(());
    }
    let keys: Vec<&str> = sent.iter().map(|(k, _)| k.as_str()).collect();
    let at: Vec<DateTime<Utc>> = sent.iter().map(|(_, a)| *a).collect();
    sqlx::query(
        "UPDATE quality.setup_forgets f SET done_at = now()
           FROM unnest($1::text[], $2::timestamptz[]) AS s(key, asked_at)
          WHERE f.key = s.key AND f.asked_at = s.asked_at AND f.done_at IS NULL",
    )
    .bind(&keys)
    .bind(&at)
    .execute(pool)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_and_namespaces() {
        assert_eq!(dataset_key("sales"), "dataset:sales");
        assert_eq!(source_key("erp__db"), "source:erp__db");
        assert_eq!(dataset_of_namespace("sales_bronze"), Some("sales"));
        assert_eq!(dataset_of_namespace("my_silver_silver"), Some("my_silver"));
        assert_eq!(dataset_of_namespace("_bronze"), None);
        assert_eq!(dataset_of_namespace("gold"), None);
    }

    #[test]
    fn the_body_names_each_key_with_when_it_was_asked() {
        let at: DateTime<Utc> = "2026-12-28T10:00:00Z".parse().unwrap();
        assert_eq!(
            body(&[("dataset:a".into(), at)]),
            json!({"setups": [{"key": "dataset:a", "before": "2026-12-28T10:00:00+00:00"}]})
        );
    }
}

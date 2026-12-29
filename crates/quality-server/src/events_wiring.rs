//! The core's events the module consumes (quality-sdk decision 0017;
//! decision 0107), read from `/v1/events` with the core's cursor, one task
//! per topic, each read waiting up to 30 s for one:
//!
//! - `orchestrator.run.started` and `orchestrator.chain.finished` (v1): a
//!   quality job's state (decision 0090, ruling 99). Each is kept in
//!   `quality.received_events` (which settles, at start, the opened cuts
//!   whose chain already ended) and applied to its jobs at once; applying
//!   one twice changes nothing.
//! - `orchestrator.run.finished` (v1): kept only when the run failed with a
//!   class, the cause of a chain that failed without a report (a run
//!   interrupted until the orchestrator gave up), `quality::job_failure`.
//! - `core.iam.changed` (v1): what each person holds is read again.
//! - `core.account.deleted` (v1): the account's owner link and groups go.
//! - `core.account.changed` (v1, decision 0112): an account created (an
//!   invitation included) or whose e-mail changed is linked to its owner
//!   by e-mail at once, not at the owners' directory's next cut.
//!
//! The cursor is confirmed once a batch is handled; a batch that fails is
//! read again. `data` is never logged.

use std::sync::Arc;
use std::time::Duration;

use quality::job_events::{
    apply, failed_run, parse, settle_ended, CHAIN_FINISHED, RUN_FINISHED, RUN_STARTED,
};
use quality_store::PgPool;
use reqwest::Method;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::core::Core;

/// The core's topic for a change of its IAM.
const IAM_CHANGED: &str = "core.iam.changed";
/// The core's topic for an account deleted.
pub(crate) const ACCOUNT_DELETED: &str = "core.account.deleted";
/// The core's topic for an account created or whose e-mail changed.
pub(crate) const ACCOUNT_CHANGED: &str = "core.account.changed";

/// What is done with a topic's events.
#[derive(Clone)]
pub(crate) struct Handlers {
    pub(crate) pool: PgPool,
    pub(crate) people: Option<crate::people::People>,
    pub(crate) deleted: Option<Arc<dyn Fn(String) + Send + Sync>>,
    /// An account created or whose e-mail changed (its owner link again).
    pub(crate) changed: Option<Arc<dyn Fn(String) + Send + Sync>>,
}

#[derive(Debug, Deserialize)]
struct Received {
    seq: i64,
    id: String,
    topic: String,
    version: i32,
    publisher: String,
    occurred_at: chrono::DateTime<chrono::Utc>,
    data: Value,
}

#[derive(Debug, Deserialize)]
struct Batch {
    events: Vec<Received>,
    cursor: i64,
}

/// Starts a reader per topic, and settles the cuts whose chain ended.
pub(crate) fn spawn(core: Arc<Core>, handlers: Handlers) {
    let pool = handlers.pool.clone();
    tokio::spawn(async move {
        match settle_ended(&pool).await {
            Ok(0) => {}
            Ok(n) => tracing::info!(cuts = n, "opened cuts whose chain had ended settled failed"),
            Err(e) => tracing::warn!("settling the opened cuts whose chain ended: {e}"),
        }
    });
    for topic in [
        RUN_STARTED,
        RUN_FINISHED,
        CHAIN_FINISHED,
        IAM_CHANGED,
        ACCOUNT_DELETED,
        ACCOUNT_CHANGED,
    ] {
        let (core, handlers) = (core.clone(), handlers.clone());
        tokio::spawn(async move {
            loop {
                if let Err(e) = round(&core, &handlers, topic).await {
                    tracing::warn!(topic, "the core's events: {e}");
                    tokio::time::sleep(Duration::from_secs(10)).await;
                }
            }
        });
    }
}

/// One read of `topic`, its events handled and the cursor confirmed.
async fn round(core: &Core, h: &Handlers, topic: &str) -> Result<(), String> {
    let path = format!("/v1/events?topic={topic}&version=1&wait=30");
    let answer = core.get(&path).await.map_err(|e| e.to_string())?;
    let batch: Batch = serde_json::from_value(answer).map_err(|_| "a batch's shape")?;
    if batch.events.is_empty() {
        return Ok(());
    }
    for e in &batch.events {
        handle(h, e).await?;
    }
    let body = json!({ "version": 1, "cursor": batch.cursor });
    core.call(
        Method::PUT,
        &format!("/v1/events/cursors/{topic}"),
        Some(&body),
    )
    .await
    .map_err(|e| e.to_string())?;
    Ok(())
}

async fn handle(h: &Handlers, e: &Received) -> Result<(), String> {
    match e.topic.as_str() {
        RUN_STARTED | CHAIN_FINISHED => {
            keep(&h.pool, e).await.map_err(|e| e.to_string())?;
            if let Some(event) = parse(&e.topic, &e.data) {
                apply(&h.pool, &event).await.map_err(|e| e.to_string())?;
            }
        }
        // Kept for the cause of a chain that failed with no report
        // (`quality::job_failure`); every other run's end is dropped.
        RUN_FINISHED if failed_run(&e.data) => {
            keep(&h.pool, e).await.map_err(|e| e.to_string())?;
        }
        IAM_CHANGED => {
            if let Some(people) = &h.people {
                people.forget();
            }
        }
        ACCOUNT_DELETED => {
            if let (Some(deleted), Some(account)) = (&h.deleted, e.data["account"].as_str()) {
                deleted(account.to_string());
            }
        }
        ACCOUNT_CHANGED => {
            if let (Some(changed), Some(account)) = (&h.changed, e.data["account"].as_str()) {
                changed(account.to_string());
            }
        }
        _ => {}
    }
    Ok(())
}

/// Keeps an orchestrator's event as the core gave it.
async fn keep(pool: &PgPool, e: &Received) -> Result<(), sqlx::Error> {
    let id = uuid::Uuid::parse_str(&e.id).unwrap_or_else(|_| uuid::Uuid::new_v4());
    sqlx::query(
        "INSERT INTO quality.received_events (seq, id, topic, version, publisher, occurred_at, data)
         VALUES ($1, $2, $3, $4, $5, $6, $7)
         ON CONFLICT DO NOTHING",
    )
    .bind(e.seq)
    .bind(id)
    .bind(&e.topic)
    .bind(e.version)
    .bind(&e.publisher)
    .bind(e.occurred_at)
    .bind(&e.data)
    .execute(pool)
    .await
    .map(|_| ())
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    fn event(topic: &str, data: Value) -> Received {
        Received {
            seq: 1,
            id: uuid::Uuid::new_v4().to_string(),
            topic: topic.into(),
            version: 1,
            publisher: "core".into(),
            occurred_at: chrono::Utc::now(),
            data,
        }
    }

    /// An account created after the owners' directory was read is linked
    /// by its event (decision 0112), a deleted one forgotten by its own;
    /// an event without an account calls nothing.
    #[tokio::test]
    async fn account_events_go_to_their_hooks() {
        let seen: Arc<Mutex<Vec<String>>> = Arc::default();
        let hook = |tag: &'static str| {
            let seen = seen.clone();
            Some(Arc::new(move |account: String| {
                seen.lock().unwrap().push(format!("{tag} {account}"));
            }) as Arc<dyn Fn(String) + Send + Sync>)
        };
        let h = Handlers {
            pool: sqlx::postgres::PgPoolOptions::new()
                .connect_lazy("postgres://nobody@127.0.0.1:1/none")
                .unwrap(),
            people: None,
            deleted: hook("deleted"),
            changed: hook("changed"),
        };
        for (topic, data) in [
            (ACCOUNT_CHANGED, json!({ "account": "a1" })),
            (ACCOUNT_DELETED, json!({ "account": "a2" })),
            (ACCOUNT_CHANGED, json!({})),
            (IAM_CHANGED, json!({ "account": "a3" })),
        ] {
            handle(&h, &event(topic, data)).await.unwrap();
        }
        assert_eq!(*seen.lock().unwrap(), ["changed a1", "deleted a2"]);
    }
}

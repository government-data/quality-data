//! What the module keeps of the core (decision 0107), read again every
//! minute: the platform's time zone (`/v1/platform`, into
//! `quality.platform`, which the schedules read) and the installation's
//! worker machines with their states (`/v1/machines`, into
//! `quality.worker_machines`, which the queue lets work). A failed read
//! keeps what was kept and is logged once until it works again.

use std::sync::Arc;
use std::time::Duration;

use quality_store::PgPool;
use serde_json::Value;

use crate::core::Core;

/// How often.
const EVERY: Duration = Duration::from_secs(60);

/// How often whether the lake's writes pause is read.
const PAUSE_EVERY: Duration = Duration::from_secs(5);

/// Reads whether the lake's writes pause (core decision 0110,
/// `GET /v1/lake/move`) every [`PAUSE_EVERY`]: [`quality::lake_pause`]. A
/// core without the route (404) has no move.
pub(crate) fn spawn_lake_pause(core: Arc<Core>) {
    tokio::spawn(async move {
        let mut was = false;
        loop {
            match core.get("/v1/lake/move").await {
                Ok(v) => {
                    let paused = v["writes_paused"].as_bool().unwrap_or(false);
                    if paused != was {
                        tracing::info!(
                            paused,
                            state = v["state"].as_str(),
                            "the lake's writes pause or go on"
                        );
                    }
                    was = paused;
                    quality::lake_pause::set(paused);
                }
                Err(crate::core::CoreError::Answered(404, _)) => quality::lake_pause::set(false),
                Err(e) => tracing::debug!("the lake's move: {e}"),
            }
            tokio::time::sleep(PAUSE_EVERY).await;
        }
    });
}

/// Starts the loop.
pub(crate) fn spawn(core: Arc<Core>, pool: PgPool) {
    tokio::spawn(async move {
        let mut failing = false;
        loop {
            match round(&core, &pool).await {
                Ok(()) => failing = false,
                Err(e) => {
                    if !failing {
                        tracing::warn!("the core's platform and machines: {e}");
                    }
                    failing = true;
                }
            }
            tokio::time::sleep(EVERY).await;
        }
    });
}

async fn round(core: &Core, pool: &PgPool) -> Result<(), String> {
    let platform = core.get("/v1/platform").await.map_err(|e| e.to_string())?;
    let timezone = platform["timezone"].as_str().map(str::to_string);
    sqlx::query(
        "INSERT INTO quality.platform (id, timezone, updated_at) VALUES (true, $1, now())
         ON CONFLICT (id) DO UPDATE SET timezone = EXCLUDED.timezone, updated_at = now()",
    )
    .bind(timezone)
    .execute(pool)
    .await
    .map_err(|e| e.to_string())?;
    let machines = core.get("/v1/machines").await.map_err(|e| e.to_string())?;
    workers(pool, &machines).await.map_err(|e| e.to_string())
}

/// The worker machines as the core lists them, replacing those kept.
async fn workers(pool: &PgPool, answer: &Value) -> Result<(), sqlx::Error> {
    let listed: Vec<(String, String)> = answer["machines"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| m["role"].as_str() == Some("worker"))
        .filter_map(|m| {
            Some((
                m["name"].as_str()?.to_string(),
                m["state"].as_str()?.to_string(),
            ))
        })
        .collect();
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM quality.worker_machines")
        .execute(&mut *tx)
        .await?;
    for (name, state) in listed {
        sqlx::query("INSERT INTO quality.worker_machines (name, state) VALUES ($1, $2)")
            .bind(name)
            .bind(state)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await
}

/// Hands the core the entity's words for its owners (decision 0112,
/// ruling 7: the core names the owners' actions and policies so) whenever
/// they change, and at start: `PUT /v1/labels`. A core without the route
/// (404) keeps its defaults; a failure is tried again the next minute.
pub(crate) fn spawn_labels(core: Arc<Core>, labels: quality::owner_labels::Labels) {
    tokio::spawn(async move {
        let mut handed: Option<Value> = None;
        loop {
            let now = serde_json::to_value(labels.get().await.labels).unwrap_or(Value::Null);
            if handed.as_ref() != Some(&now) {
                match core
                    .call(reqwest::Method::PUT, "/v1/labels", Some(&now))
                    .await
                {
                    Ok(_) => {
                        tracing::info!("the owners' labels handed to the core");
                        handed = Some(now);
                    }
                    Err(crate::core::CoreError::Answered(404, _)) => {
                        handed = Some(now);
                    }
                    Err(e) => tracing::warn!("the owners' labels: the core: {e}"),
                }
            }
            tokio::time::sleep(EVERY).await;
        }
    });
}

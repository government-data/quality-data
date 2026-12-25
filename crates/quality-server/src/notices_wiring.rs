//! Quality's notifications in the platform's bell (core decision 0113,
//! slice 3), over the core's `PUT/DELETE /v1/notifications/{key}` with the
//! module's machine token: a round every `QUALITY_NOTICES_EVERY_SECS` (5
//! by default) sends what changed ([`quality::notices::reconcile`]). A core
//! without the route (no feature `notifications`: 404) is asked again an
//! hour later; one that does not answer, half a minute later. Nothing
//! waits for the bell: a failed round only logs.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use quality::notices::reconcile::{Bell, BellError};
use reqwest::Method;
use serde_json::Value;

use crate::core::{Core, CoreError};

/// The bell over the core.
pub(crate) struct CoreBell(pub(crate) Arc<Core>);

fn bell_error(e: CoreError) -> BellError {
    match e {
        CoreError::Answered(404 | 405, _) => BellError::Missing,
        CoreError::Answered(422 | 400 | 403, why) => BellError::Refused(why),
        other => BellError::Down(other.to_string()),
    }
}

#[async_trait]
impl Bell for CoreBell {
    async fn put(&self, key: &str, body: &Value) -> Result<(), BellError> {
        let path = format!("/v1/notifications/{key}");
        self.0
            .call(Method::PUT, &path, Some(body))
            .await
            .map(|_| ())
            .map_err(bell_error)
    }

    async fn remove(&self, key: &str) -> Result<(), BellError> {
        let path = format!("/v1/notifications/{key}");
        match self.0.call(Method::DELETE, &path, None).await {
            Ok(_) => Ok(()),
            Err(e) => Err(bell_error(e)),
        }
    }
}

/// Starts the rounds.
pub(crate) fn spawn(core: &Arc<Core>, pool: quality_store::PgPool) {
    let every = std::env::var("QUALITY_NOTICES_EVERY_SECS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|v| *v > 0)
        .map_or(Duration::from_secs(5), Duration::from_secs);
    let bell = CoreBell(core.clone());
    tokio::spawn(async move {
        loop {
            let pause = match quality::notices::reconcile::round(&pool, &bell).await {
                Ok(r) if r.missing => {
                    tracing::info!("notifications: the core has none: asked again in an hour");
                    Duration::from_secs(3600)
                }
                Ok(r) if r.failed > 0 => Duration::from_secs(30).max(every),
                Ok(r) => {
                    if r.sent + r.removed > 0 {
                        tracing::debug!(sent = r.sent, removed = r.removed, "notifications");
                    }
                    every
                }
                Err(e) => {
                    tracing::warn!("notifications: a round failed: {e}");
                    Duration::from_secs(30).max(every)
                }
            };
            tokio::time::sleep(pause).await;
        }
    });
}

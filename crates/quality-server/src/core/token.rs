//! The module's machine client's access token for an audience (the core's
//! `core`, the orchestrator's `orchestrator`), from the provider's
//! `<issuer>/oauth/token` (client credentials), kept until a minute before
//! it expires.

use std::time::{Duration, Instant};

use serde_json::Value;
use tokio::sync::Mutex;

/// A token is no longer used this long before it expires.
const MARGIN: Duration = Duration::from_secs(60);

/// The module's OIDC machine client: its id and secret, never in `Debug`.
#[derive(Clone)]
pub(crate) struct MachineClient {
    pub(crate) id: String,
    pub(crate) secret: String,
}

impl std::fmt::Debug for MachineClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MachineClient")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
pub(crate) struct CoreToken {
    http: reqwest::Client,
    url: String,
    client: MachineClient,
    audience: String,
    held: Mutex<Option<(String, Instant)>>,
}

impl CoreToken {
    pub(crate) fn new(
        http: reqwest::Client,
        issuer: &str,
        client: MachineClient,
        audience: &str,
    ) -> Self {
        Self {
            http,
            url: format!("{issuer}/oauth/token"),
            client,
            audience: audience.to_string(),
            held: Mutex::new(None),
        }
    }

    /// The token, fetched again when none is held or it is about to
    /// expire; `None` when the provider gave none.
    pub(crate) async fn get(&self) -> Option<String> {
        let mut held = self.held.lock().await;
        if let Some((token, until)) = held.as_ref() {
            if Instant::now() < *until {
                return Some(token.clone());
            }
        }
        let fetched = self.fetch().await;
        if fetched.is_none() {
            tracing::warn!("core token: the provider gave no token");
        }
        *held = fetched;
        held.as_ref().map(|(t, _)| t.clone())
    }

    /// Drops the held token (the core refused it).
    pub(crate) async fn forget(&self) {
        *self.held.lock().await = None;
    }

    async fn fetch(&self) -> Option<(String, Instant)> {
        let res = self
            .http
            .post(&self.url)
            .basic_auth(&self.client.id, Some(&self.client.secret))
            .form(&[
                ("grant_type", "client_credentials"),
                ("audience", self.audience.as_str()),
            ])
            .send()
            .await
            .ok()?;
        if !res.status().is_success() {
            return None;
        }
        let v: Value = res.json().await.ok()?;
        let token = v.get("access_token")?.as_str()?.to_string();
        let secs = v.get("expires_in").and_then(Value::as_u64).unwrap_or(300);
        let keep = Duration::from_secs(secs).saturating_sub(MARGIN);
        Some((token, Instant::now() + keep.max(Duration::from_secs(10))))
    }
}

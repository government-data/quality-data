//! The core as the quality module calls it (decision 0107): its `/v1`
//! routes on the internal entry point (`CORE_URL`, the master's name and
//! `/api`), with the module's machine certificate (mutual TLS) and an
//! access token of its machine client for the audience `core`
//! ([`token::CoreToken`]); and the provider's keys, which sign the machine
//! tokens of whoever calls the module ([`keys::CoreKeys`]).
//!
//! Settings, as the update agent writes them for every module (quality-sdk
//! decision 0012): `CORE_URL`, `QD_OIDC_ISSUER`, `QD_OIDC_MACHINE_CLIENT_ID`
//! and its secret in `QD_OIDC_MACHINE_SECRET_FILE`
//! (`/run/secrets/oidc-machine-secret`), and `QD_MACHINE_DIR`
//! (`/run/qd-node`: `ca.crt`, `machine.pem`). Without `CORE_URL` (a
//! development server alone) there is no core: what needs it is not served.

pub(crate) mod keys;
pub(crate) mod token;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use reqwest::{Method, StatusCode};
use serde_json::Value;

use self::keys::CoreKeys;
use self::token::{CoreToken, MachineClient};

/// The audience of the core's `/v1` routes.
pub(crate) const CORE_AUDIENCE: &str = "core";

/// How many times a call the core's entry point refused as too many (429:
/// its rate limit per machine, 50 a second with bursts of 100) is tried
/// again, after the wait it asks for or a growing one. A campaign approved
/// for hundreds of advisors makes that many calls at once.
const RETRIES_ON_429: u32 = 5;
/// The longest wait before trying again.
const LONGEST_WAIT: Duration = Duration::from_secs(10);

/// The wait before try `attempt` (from 0) of a call answered 429: the
/// answer's `Retry-After` seconds, else 250 ms doubling; never above
/// [`LONGEST_WAIT`].
pub(crate) fn wait_after_429(attempt: u32, retry_after: Option<&str>) -> Duration {
    let asked = retry_after
        .and_then(|v| v.trim().parse::<u64>().ok())
        .map(Duration::from_secs);
    asked
        .unwrap_or_else(|| Duration::from_millis(250u64.saturating_mul(1 << attempt.min(6))))
        .min(LONGEST_WAIT)
}

/// A call the core did not answer as asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CoreError {
    /// No token, no answer, or one that was not read: worth trying again.
    Down(String),
    /// The core answered this status, with its body's `error` if any.
    Answered(u16, String),
}

impl std::fmt::Display for CoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Down(why) => write!(f, "the core did not answer: {why}"),
            Self::Answered(status, why) => write!(f, "the core answered {status}: {why}"),
        }
    }
}

/// The core: where it is, how the module is known to it, and its keys.
#[derive(Debug)]
pub(crate) struct Core {
    pub(crate) http: reqwest::Client,
    base: String,
    token: CoreToken,
    /// The module's machine client, for a token of another audience.
    pub(crate) client: MachineClient,
    pub(crate) keys: CoreKeys,
    /// The provider's issuer, as its tokens name it.
    pub(crate) issuer: String,
}

impl Core {
    /// The master's name, as `CORE_URL` names it: where the other modules'
    /// internal routes are too (`https://<name>/modules/<module>/…`).
    pub(crate) fn host(&self) -> Option<&str> {
        self.base
            .split_once("://")?
            .1
            .split(['/', ':'])
            .next()
            .filter(|h| !h.is_empty())
    }
}

fn setting(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

impl Core {
    /// From the environment; `None` without `CORE_URL`.
    pub(crate) fn from_env() -> Result<Option<Arc<Self>>, String> {
        let Some(base) = setting("CORE_URL") else {
            return Ok(None);
        };
        let issuer = setting("QD_OIDC_ISSUER").ok_or("QD_OIDC_ISSUER is required with CORE_URL")?;
        let id = setting("QD_OIDC_MACHINE_CLIENT_ID")
            .ok_or("QD_OIDC_MACHINE_CLIENT_ID is required with CORE_URL")?;
        let secret_file = setting("QD_OIDC_MACHINE_SECRET_FILE")
            .unwrap_or_else(|| "/run/secrets/oidc-machine-secret".into());
        let secret = std::fs::read_to_string(&secret_file)
            .map_err(|e| format!("QD_OIDC_MACHINE_SECRET_FILE: {}", e.kind()))?
            .trim()
            .to_string();
        let dir = setting("QD_MACHINE_DIR").unwrap_or_else(|| "/run/qd-node".into());
        let http = machine_http(Path::new(&dir))?;
        Ok(Some(Arc::new(Self::new(
            http,
            &base,
            &issuer,
            MachineClient { id, secret },
        ))))
    }

    pub(crate) fn new(
        http: reqwest::Client,
        base: &str,
        issuer: &str,
        client: MachineClient,
    ) -> Self {
        let issuer = issuer.trim_end_matches('/').to_string();
        Self {
            token: CoreToken::new(http.clone(), &issuer, client.clone(), CORE_AUDIENCE),
            client,
            keys: CoreKeys::new(http.clone(), &issuer),
            http,
            base: base.trim_end_matches('/').to_string(),
            issuer,
        }
    }

    /// `method path` with `body` as JSON; the answer's JSON (`Null` when it
    /// has none) on a 2xx.
    pub(crate) async fn call(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<(StatusCode, Value), CoreError> {
        let body = body
            .map(serde_json::to_vec)
            .transpose()
            .map_err(|e| CoreError::Down(e.to_string()))?;
        let (status, bytes) = self.send(method, path, body, true).await?;
        let value: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        if status.is_success() {
            Ok((status, value))
        } else {
            let why = value["error"].as_str().unwrap_or_default().to_string();
            Err(CoreError::Answered(status.as_u16(), why))
        }
    }

    pub(crate) async fn get(&self, path: &str) -> Result<Value, CoreError> {
        self.call(Method::GET, path, None).await.map(|(_, v)| v)
    }

    /// `method path` with raw bytes; the status and the answer's bytes.
    pub(crate) async fn bytes(
        &self,
        method: Method,
        path: &str,
        body: Option<Vec<u8>>,
    ) -> Result<(StatusCode, Vec<u8>), CoreError> {
        self.send(method, path, body, false).await
    }

    /// `method path` with `body` (JSON when `json`), tried again while the
    /// core's entry point answers 429 ([`wait_after_429`]); the status and
    /// the answer's bytes.
    async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<Vec<u8>>,
        json: bool,
    ) -> Result<(StatusCode, Vec<u8>), CoreError> {
        let mut attempt = 0;
        loop {
            let token = self
                .token
                .get()
                .await
                .ok_or_else(|| CoreError::Down("no machine token".into()))?;
            let mut request = self
                .http
                .request(method.clone(), format!("{}{path}", self.base))
                .bearer_auth(token);
            request = with_request_id(request);
            if let Some(body) = &body {
                if json {
                    request = request.header(reqwest::header::CONTENT_TYPE, "application/json");
                }
                request = request.body(body.clone());
            }
            let response = request
                .send()
                .await
                .map_err(|e| CoreError::Down(e.without_url().to_string()))?;
            let status = response.status();
            if status == StatusCode::TOO_MANY_REQUESTS && attempt < RETRIES_ON_429 {
                let asked = response
                    .headers()
                    .get(reqwest::header::RETRY_AFTER)
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_owned);
                tokio::time::sleep(wait_after_429(attempt, asked.as_deref())).await;
                attempt += 1;
                continue;
            }
            if status == StatusCode::UNAUTHORIZED {
                self.token.forget().await;
            }
            let bytes = response
                .bytes()
                .await
                .map_err(|e| CoreError::Down(e.without_url().to_string()))?;
            return Ok((status, bytes.to_vec()));
        }
    }
}

/// `request` naming the request being served (`x-request-id`), when there
/// is one: the core's lines for the call, and an audit entry it writes,
/// carry the id of the person's request (sdk decision 0027's request id).
pub(crate) fn with_request_id(request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
    match http_kit::telemetry::current_request_id() {
        Some(id) => request.header(http_kit::telemetry::REQUEST_ID_HEADER, id),
        None => request,
    }
}

/// An HTTP client that presents the machine's certificate (`machine.pem`:
/// certificate then key) and trusts the installation's CA (`ca.crt`).
fn machine_http(dir: &Path) -> Result<reqwest::Client, String> {
    let read = |f: &str| std::fs::read(dir.join(f)).map_err(|e| format!("{f}: {}", e.kind()));
    let identity = reqwest::Identity::from_pem(&read("machine.pem")?)
        .map_err(|_| "machine.pem: not a certificate and key".to_string())?;
    let ca = reqwest::Certificate::from_pem(&read("ca.crt")?)
        .map_err(|_| "ca.crt: not a certificate".to_string())?;
    reqwest::Client::builder()
        .use_rustls_tls()
        .identity(identity)
        .add_root_certificate(ca)
        .timeout(Duration::from_secs(60))
        .build()
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_call_names_the_request_it_serves_and_none_outside_one() {
        let http = reqwest::Client::new();
        let built = |http: &reqwest::Client| {
            with_request_id(http.get("http://core.invalid/v1/platform"))
                .build()
                .unwrap()
        };
        let inside =
            http_kit::telemetry::in_request("abc-123".into(), async { built(&http) }).await;
        assert_eq!(inside.headers()["x-request-id"], "abc-123");
        assert!(built(&http).headers().get("x-request-id").is_none());
    }

    #[test]
    fn a_429_waits_as_asked_else_longer_each_time_and_never_too_long() {
        assert_eq!(wait_after_429(0, Some("2")), Duration::from_secs(2));
        assert_eq!(wait_after_429(3, Some("60")), LONGEST_WAIT);
        assert_eq!(wait_after_429(0, None), Duration::from_millis(250));
        assert_eq!(wait_after_429(1, Some("soon")), Duration::from_millis(500));
        assert_eq!(wait_after_429(4, None), Duration::from_secs(4));
        assert_eq!(wait_after_429(9, None), LONGEST_WAIT);
    }
}

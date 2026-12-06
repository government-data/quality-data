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
        let token = self
            .token
            .get()
            .await
            .ok_or_else(|| CoreError::Down("no machine token".into()))?;
        let mut request = self
            .http
            .request(method, format!("{}{path}", self.base))
            .bearer_auth(token);
        if let Some(body) = body {
            request = request.json(body);
        }
        let response = request
            .send()
            .await
            .map_err(|e| CoreError::Down(e.without_url().to_string()))?;
        let status = response.status();
        if status == StatusCode::UNAUTHORIZED {
            self.token.forget().await;
        }
        let bytes = response
            .bytes()
            .await
            .map_err(|e| CoreError::Down(e.without_url().to_string()))?;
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
        let token = self
            .token
            .get()
            .await
            .ok_or_else(|| CoreError::Down("no machine token".into()))?;
        let mut request = self
            .http
            .request(method, format!("{}{path}", self.base))
            .bearer_auth(token);
        if let Some(body) = body {
            request = request.body(body);
        }
        let response = request
            .send()
            .await
            .map_err(|e| CoreError::Down(e.without_url().to_string()))?;
        let status = response.status();
        if status == StatusCode::UNAUTHORIZED {
            self.token.forget().await;
        }
        let bytes = response
            .bytes()
            .await
            .map_err(|e| CoreError::Down(e.without_url().to_string()))?;
        Ok((status, bytes.to_vec()))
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

//! The people's API (decision 0107): who calls is the core's session, as
//! Traefik's forward authentication tells it (`X-Auth-User`, the account,
//! replaced by Traefik whatever the client sent; the route reaches this
//! server through Traefik alone); what they may do is what the core's
//! `/v1/iam/effective` answers for them ([`crate::access::Held`]), kept a
//! minute and dropped when the core says its IAM changed; and what they do
//! is recorded in the core's audit chain (`POST /v1/audit`). A change
//! carries the `csrf` cookie's value in `X-CSRF-Token`, as the core's own
//! routes ask (the cookie is the core's, on the same site).
//!
//! A service account's token (decision 0114, point 4; the core's gate
//! takes `Authorization: Bearer <key>.<secret>`) comes as its owner in
//! `X-Auth-User` and the account in `X-Auth-Service-Account`: what it may
//! do is what `/v1/iam/effective?subject=<owner>&service_account=<id>`
//! answers, its `ceiling` narrowing the owner's ([`Held::can`]), kept per
//! owner and service account. Such a request carries no cookie and so no
//! CSRF token: none is asked of it. The `Authorization` header is never
//! logged nor sent on.
//!
//! Each request gets a [`contracts::Caller`]; the module never sees a
//! session.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{Request, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Json;
use contracts::{Access, AuditEntry, AuditTrail, Caller, Change, ViewDetail};
use serde_json::{json, Value};

use crate::access::Held;
use crate::core::Core;

/// How long what the core says a person holds is kept.
const KEPT_FOR: Duration = Duration::from_secs(60);

/// The account's id, as Traefik passes it from the core's gate.
const USER: &str = "x-auth-user";

/// The service account whose token came (empty for a person's session),
/// as Traefik passes it from the core's gate.
const SERVICE_ACCOUNT: &str = "x-auth-service-account";

/// What the people's routes need: the core, and what each person holds.
/// What each caller (an account, and the service account whose token it
/// sent, or none) holds, and when it was read.
type HeldByCaller = HashMap<(String, String), (Held, Instant)>;

#[derive(Clone)]
pub(crate) struct People {
    core: Arc<Core>,
    /// By account and service account (empty: the person's own).
    held: Arc<Mutex<HeldByCaller>>,
    /// Who links a person to their owner code, the first time the
    /// module sees them (decision 0098, ruling 1).
    links: Option<Arc<quality::owner_links::Linker>>,
    seen: Arc<Mutex<std::collections::HashSet<String>>>,
}

impl People {
    pub(crate) fn new(core: Arc<Core>) -> Self {
        Self {
            core,
            held: Arc::default(),
            links: None,
            seen: Arc::default(),
        }
    }

    pub(crate) fn with_links(mut self, links: Option<Arc<quality::owner_links::Linker>>) -> Self {
        self.links = links;
        self
    }

    /// Links `account` again, once per process: as the core did at each
    /// sign-in. A failure is logged, never the request's.
    fn seen(&self, account: &str) {
        let Some(links) = self.links.clone() else {
            return;
        };
        let first = self
            .seen
            .lock()
            .map(|mut seen| seen.insert(account.to_string()))
            .unwrap_or(false);
        if first {
            let account = account.to_string();
            tokio::spawn(async move {
                if let Err(e) = links.relink(&account).await {
                    tracing::warn!("owner link at first sight: {e}");
                }
            });
        }
    }

    /// Forgets what every person holds (the core's IAM changed).
    pub(crate) fn forget(&self) {
        if let Ok(mut held) = self.held.lock() {
            held.clear();
        }
    }

    async fn held(&self, account: &str, service_account: Option<&str>) -> Result<Held, StatusCode> {
        let key = (
            account.to_string(),
            service_account.unwrap_or("").to_string(),
        );
        if let Ok(held) = self.held.lock() {
            if let Some((h, at)) = held.get(&key) {
                if at.elapsed() < KEPT_FOR {
                    return Ok(h.clone());
                }
            }
        }
        let path = match service_account {
            Some(sa) => format!(
                "/v1/iam/effective?subject={account}&service_account={sa}&also={CORE_ACTIONS}"
            ),
            None => format!("/v1/iam/effective?subject={account}&also={CORE_ACTIONS}"),
        };
        let answer = match self.core.get(&path).await {
            Ok(v) => v,
            Err(crate::core::CoreError::Answered(404, _)) => return Err(StatusCode::UNAUTHORIZED),
            Err(e) => {
                tracing::warn!("people: what a person holds: {e}");
                return Err(StatusCode::SERVICE_UNAVAILABLE);
            }
        };
        let held = Held::from_effective(&answer).ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
        if let Ok(mut kept) = self.held.lock() {
            kept.insert(key, (held.clone(), Instant::now()));
        }
        Ok(held)
    }
}

/// The core's actions the module checks besides its own (`also`): a users
/// administrator links people to owner codes and delegates them
/// ([`quality::owner_links_api::MANAGE`]).
const CORE_ACTIONS: &str = quality::owner_links_api::MANAGE;

fn refused(status: StatusCode, error: &str) -> Response {
    (status, Json(json!({ "error": error }))).into_response()
}

/// The `csrf` cookie's value, if the request carries it.
fn csrf_cookie(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(axum::http::header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(name, _)| *name == "csrf")
        .map(|(_, value)| value.to_string())
}

/// A change carries the cookie's value in the header; a read needs none.
pub(crate) fn csrf_ok(method: &Method, headers: &HeaderMap) -> bool {
    if matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS) {
        return true;
    }
    let header = headers.get("x-csrf-token").and_then(|v| v.to_str().ok());
    match (header, csrf_cookie(headers)) {
        (Some(h), Some(c)) => !h.is_empty() && h == c,
        _ => false,
    }
}

/// The caller of every people's route.
pub(crate) async fn caller(
    State(people): State<People>,
    mut request: Request,
    next: Next,
) -> Response {
    let headers = request.headers();
    let Some(account) = headers
        .get(USER)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
    else {
        return refused(StatusCode::UNAUTHORIZED, "unauthorized");
    };
    let service_account = service_account_of(headers);
    if service_account.is_none() && !csrf_ok(request.method(), headers) {
        return refused(StatusCode::FORBIDDEN, "csrf");
    }
    let ip = headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').next())
        .map_or_else(|| "-".to_string(), |v| v.trim().to_string());
    let user_agent = headers
        .get(axum::http::header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    people.seen(&account);
    let held = match people.held(&account, service_account.as_deref()).await {
        Ok(h) => h,
        Err(StatusCode::UNAUTHORIZED) => return refused(StatusCode::UNAUTHORIZED, "unauthorized"),
        Err(status) => return refused(status, "unavailable"),
    };
    let caller = Caller::new(
        account,
        service_account,
        ip,
        user_agent,
        Arc::new(HeldAccess(held)),
        Arc::new(CoreTrail(people.core.clone())),
    );
    request.extensions_mut().insert(caller);
    next.run(request).await
}

/// The service account a request's token is of: the gate's header, when
/// not empty and made of the characters an id has.
fn service_account_of(headers: &HeaderMap) -> Option<String> {
    headers
        .get(SERVICE_ACCOUNT)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| {
            !v.is_empty()
                && v.len() <= 128
                && v.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        })
        .map(str::to_string)
}

/// What the caller may do.
struct HeldAccess(Held);

impl Access for HeldAccess {
    fn can(&self, action: &str, resource: &str) -> bool {
        self.0.can(action, resource)
    }

    fn can_some(&self, action: &str) -> bool {
        self.0.can_some(action)
    }

    fn can_every(&self, action: &str, kind: &str) -> bool {
        self.0.can_every(action, kind)
    }
}

/// The core's audit chain.
struct CoreTrail(Arc<Core>);

fn event(change: Change) -> &'static str {
    match change {
        Change::Created => "created",
        Change::Changed => "changed",
        Change::SecretsChanged => "secrets_changed",
        Change::Deleted => "deleted",
        Change::Ran => "ran",
        Change::Approved => "approved",
        Change::Viewed => "viewed",
    }
}

fn entry_of(by: &Caller, entry: &AuditEntry) -> Value {
    json!({
        "event": event(entry.change),
        "subject": by.account,
        "service_account": by.service_account,
        "action": entry.action,
        "resource": entry.resource,
        "ip": by.ip,
        "user_agent": by.user_agent,
    })
}

impl CoreTrail {
    async fn send(&self, body: Value) -> Result<(), String> {
        self.0
            .call(reqwest::Method::POST, "/v1/audit", Some(&body))
            .await
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

#[async_trait::async_trait]
impl AuditTrail for CoreTrail {
    async fn record(&self, by: &Caller, entry: &AuditEntry) -> Result<(), String> {
        self.send(entry_of(by, entry)).await
    }

    async fn record_view(
        &self,
        by: &Caller,
        entry: &AuditEntry,
        detail: &ViewDetail,
    ) -> Result<(), String> {
        if entry.change != Change::Viewed {
            return Err(format!("a view's detail on a {:?} entry", entry.change));
        }
        let mut body = entry_of(by, entry);
        body["job"] = json!(detail.job);
        body["view"] = json!({
            "purpose": detail.reason.purpose().key(),
            "reference": detail.reason.reference().map(|r| r.as_str().to_string()),
            "rows_shown": detail.rows_shown,
            "fields_shown": detail.fields_shown,
        });
        self.send(body).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn a_service_account_is_the_gate_s_header_when_it_holds_an_id() {
        let mut h = HeaderMap::new();
        assert_eq!(service_account_of(&h), None);
        h.insert(SERVICE_ACCOUNT, HeaderValue::from_static(""));
        assert_eq!(service_account_of(&h), None, "a person's session");
        h.insert(SERVICE_ACCOUNT, HeaderValue::from_static("a/b"));
        assert_eq!(service_account_of(&h), None);
        h.insert(
            SERVICE_ACCOUNT,
            HeaderValue::from_static("0b9c6a1e-0000-4000-8000-000000000051"),
        );
        assert_eq!(
            service_account_of(&h).as_deref(),
            Some("0b9c6a1e-0000-4000-8000-000000000051")
        );
    }

    #[test]
    fn a_change_carries_the_cookies_value() {
        let mut h = HeaderMap::new();
        assert!(csrf_ok(&Method::GET, &h));
        assert!(!csrf_ok(&Method::POST, &h));
        h.insert("cookie", HeaderValue::from_static("session=x; csrf=abc"));
        assert!(!csrf_ok(&Method::POST, &h), "no header");
        h.insert("x-csrf-token", HeaderValue::from_static("abd"));
        assert!(!csrf_ok(&Method::DELETE, &h), "another value");
        h.insert("x-csrf-token", HeaderValue::from_static("abc"));
        assert!(csrf_ok(&Method::PUT, &h));
    }
}

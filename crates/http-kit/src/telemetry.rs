//! Request-scoped observability (bead authapp-e2bac5).
//!
//! Every request is assigned an id that is threaded through three places at
//! once: the `tracing` span it runs in (so every structured log line emitted
//! during the request carries `request_id`), the `x-request-id` response header
//! (so a client — or an upstream proxy — can correlate), and a task-local the
//! error type reads (so an [`crate::error::ApiError`]'s `trace_id` is that same
//! id). One id, visible in the logs, the response header, and the error body.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use axum::extract::Request;
use axum::http::{HeaderName, HeaderValue};
use axum::middleware::Next;
use axum::response::Response;
use tracing::Instrument;

/// The request-id header, both accepted (to continue a trace an upstream proxy
/// started) and echoed back on the response.
///
/// Trusted only from a hop of the installation (sdk decision 0027's request
/// id): the core's Traefik removes a client's own on its public entry point
/// (`request-id-untrusted`), so an inbound id is the one the core's
/// forward-auth answer handed this module (`authResponseHeaders`), or one a
/// machine of the installation forwards. Exported for the calls that
/// forward it (the core's `/v1`, the orchestrator).
pub const REQUEST_ID_HEADER: &str = "x-request-id";

/// An inbound id, if it is one: 1 to 128 characters of letters, digits and
/// `-_.:`. Anything else (spaces, quotes, control characters) is replaced
/// by a new id, so it can be logged and stored as it is.
pub fn inbound_id(value: &str) -> Option<&str> {
    let value = value.trim();
    let ok = (1..=128).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'));
    ok.then_some(value)
}

tokio::task_local! {
    static REQUEST_ID: String;
}

/// The current request's id, when called from within a request handled by
/// [`request_context`]. Returns `None` outside that scope (e.g. in a unit test),
/// so callers fall back to [`new_id`].
pub fn current_request_id() -> Option<String> {
    REQUEST_ID.try_with(|id| id.clone()).ok()
}

/// `fut` run as part of the request `id`: what it logs and audits names that
/// id, as inside [`request_context`] (a test, or work a request hands on).
pub async fn in_request<F: std::future::Future>(id: String, fut: F) -> F::Output {
    REQUEST_ID.scope(id, fut).await
}

/// A fresh, short correlation id. Not cryptographic — just unique enough to tie
/// a request's logs, its response header, and any error body together: the
/// current time in nanoseconds mixed with a per-process monotonic counter.
pub fn new_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    format!("{:016x}", nanos ^ n.rotate_left(32))
}

/// Outermost middleware: assign the request an id (reusing a sane inbound
/// `x-request-id` for cross-service tracing, else generating one), run the rest
/// of the stack inside a `request` span carrying that id — and inside the
/// task-local the error type reads — then echo the id in the response header.
///
/// Inside another `request_context` (a router nested in one that has it) it
/// only passes the request on: one id and one span per request.
pub async fn request_context(request: Request, next: Next) -> Response {
    if current_request_id().is_some() {
        return next.run(request).await;
    }
    let method = request.method().clone();
    let path = request.uri().path().to_string();
    let id = request
        .headers()
        .get(REQUEST_ID_HEADER)
        .and_then(|v| v.to_str().ok())
        .and_then(inbound_id)
        .map(str::to_string)
        .unwrap_or_else(new_id);

    let span = tracing::info_span!("request", %method, path = %path, request_id = %id);

    // Run the stack inside the span and the request-id task-local, then emit one
    // structured completion line per request — carrying the span's `request_id`,
    // so every request produces a JSON log tied to the id the client sees.
    let served = async move {
        let start = Instant::now();
        let response = next.run(request).await;
        let elapsed = start.elapsed();
        let status = response.status().as_u16();
        let content_length = response
            .headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<u64>().ok());
        // A number, rounded once to hundredths of a millisecond.
        let duration_ms = (elapsed.as_secs_f64() * 100_000.0).round() / 100.0;

        let cause = response.extensions().get::<Cause>().map(|c| c.0);
        completed(status, duration_ms, content_length.unwrap_or(0), cause);
        response
    };
    let mut response = REQUEST_ID.scope(id.clone(), served.instrument(span)).await;

    if let Ok(value) = HeaderValue::from_str(&id) {
        response
            .headers_mut()
            .insert(HeaderName::from_static(REQUEST_ID_HEADER), value);
    }
    response
}

/// Why a request answered `5xx`: a fixed error kind (`internal_error`,
/// `catalog_unavailable`), never a value, a body, a key or personal data
/// (decision 0026, point 5). A handler puts it in the response's extensions
/// ([`with_cause`]); [`request_context`] writes it as the `cause` of the
/// request's line, and the client never sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cause(pub &'static str);

/// `response` with `cause` as the reason its request's line gives.
pub fn with_cause(mut response: Response, cause: &'static str) -> Response {
    response.extensions_mut().insert(Cause(cause));
    response
}

/// The request's one line, at the level its status calls for: an answer
/// (`1xx`, `2xx`, a redirect) is `DEBUG` (its count and latency are
/// metrics, who made it the audit: sdk decision 0027, point 4), the
/// client's error `WARN`, the server's `ERROR` with its cause when the
/// handler gave one.
fn completed(status: u16, duration_ms: f64, bytes: u64, cause: Option<&'static str>) {
    match (status, cause) {
        (100..=399, _) => tracing::debug!(status, duration_ms, bytes, "request completed"),
        (400..=499, _) => tracing::warn!(status, duration_ms, "client error"),
        (_, Some(cause)) => tracing::error!(status, duration_ms, cause, "server error"),
        (_, None) => tracing::error!(status, duration_ms, "server error"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_inbound_id_is_kept_only_when_plain() {
        assert_eq!(inbound_id(" 0123abcd "), Some("0123abcd"));
        assert_eq!(inbound_id("a-b_c.d:e"), Some("a-b_c.d:e"));
        assert_eq!(inbound_id(""), None);
        assert_eq!(inbound_id("a b"), None);
        assert_eq!(inbound_id("a\"b"), None);
        assert_eq!(inbound_id(&"x".repeat(129)), None);
        assert!(inbound_id(&new_id()).is_some());
    }

    #[test]
    fn ids_are_distinct() {
        assert_ne!(new_id(), new_id());
    }

    #[tokio::test]
    async fn current_request_id_is_none_outside_a_request() {
        assert!(current_request_id().is_none());
    }

    #[tokio::test]
    async fn current_request_id_is_readable_inside_the_scope() {
        let seen = REQUEST_ID
            .scope("abc123".to_string(), async { current_request_id() })
            .await;
        assert_eq!(seen.as_deref(), Some("abc123"));
    }
}

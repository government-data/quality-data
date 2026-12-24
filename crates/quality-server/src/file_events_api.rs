//! The lake's events of files sources' objects (quality decision 0114,
//! amendment of 2026-12-24), on the module's route of the internal entry
//! point (`/modules/quality/internal/quality/v1/file-events`, Traefik takes
//! the prefix off): RustFS posts each event with the lake machine's
//! certificate, which Traefik verified against the installation's CA and
//! passes as `X-Forwarded-Tls-Client-Cert(-Info)`, and the token quality
//! gave the lake (`Authorization: Bearer`).
//!
//! Taken only from a lake machine (`O=qd`, `OU=lake` or `lake-replica`)
//! whose certificate the installation has not revoked (the node agent's
//! lists in `QD_MACHINE_DIR`), with the token. Of the body only each
//! record's bucket and key are kept; the answer is at once (`200`), the
//! work done by [`quality::files_events::handle_pending`]. Nothing of the
//! body nor the token is logged.

use std::path::PathBuf;

use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use base64::Engine;
use quality_store::PgPool;
use serde_json::{json, Value};

/// The route, as the lake's target names it under the module's prefix.
pub(crate) const PATH: &str = "/internal/quality/v1/file-events";

/// The roles of the machines that hold the lake.
const LAKE_ROLES: [&str; 2] = ["lake", "lake-replica"];

/// The header Traefik writes the verified client certificate in (PEM body).
const CLIENT_CERT: &str = "x-forwarded-tls-client-cert";

/// A webhook body: a few records.
const BODY_LIMIT: usize = 1024 * 1024;

#[derive(Clone)]
struct Receiver {
    pool: PgPool,
    token: String,
    machine_dir: PathBuf,
}

/// The token the lake sends: derived from the module's sealing key, so
/// every replica of the server and every restart agree, and no secret
/// more is kept.
pub(crate) fn token(sealing_key: &str) -> String {
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, sealing_key.as_bytes());
    let tag = ring::hmac::sign(&key, b"quality file events token v1");
    tag.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

/// The route; `token` as [`token`] made it.
pub(crate) fn routes(pool: PgPool, token: String) -> Router {
    let machine_dir = std::env::var_os("QD_MACHINE_DIR")
        .filter(|v| !v.is_empty())
        .map_or_else(|| PathBuf::from("/run/qd-node"), PathBuf::from);
    Router::new()
        .route(PATH, post(receive).layer(DefaultBodyLimit::max(BODY_LIMIT)))
        .with_state(Receiver {
            pool,
            token,
            machine_dir,
        })
}

fn refused(status: StatusCode, error: &str) -> Response {
    (status, Json(json!({ "error": error }))).into_response()
}

fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

/// Why the request is not the lake's; none when it is.
fn not_the_lake(r: &Receiver, headers: &HeaderMap) -> Option<&'static str> {
    let Some((role, _)) = crate::configuration_api::machine(headers) else {
        return Some("certificate");
    };
    if !LAKE_ROLES.contains(&role.as_str()) {
        return Some("certificate");
    }
    // The certificate itself, for the installation's revocation lists.
    let der = headers
        .get(CLIENT_CERT)
        .and_then(|v| v.to_str().ok())
        .and_then(crate::configuration_api::percent_decode)
        .map(|pem| pem.replace(['\n', '\r', ' '], ""))
        .and_then(|b64| base64::engine::general_purpose::STANDARD.decode(b64).ok());
    let Some(presented) = der
        .as_deref()
        .and_then(logging::metrics::revoked::presented)
    else {
        return Some("certificate");
    };
    if logging::metrics::revoked::refused(&r.machine_dir, &presented).is_some() {
        return Some("revoked");
    }
    let bearer = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    match bearer {
        Some(t) if same(t.trim().as_bytes(), r.token.as_bytes()) => None,
        _ => Some("token"),
    }
}

async fn receive(
    State(r): State<Receiver>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    if let Some(why) = not_the_lake(&r, &headers) {
        tracing::warn!(why, "a file event refused: not the lake's");
        return refused(StatusCode::FORBIDDEN, why);
    }
    let Ok(value) = serde_json::from_slice::<Value>(&body) else {
        return refused(StatusCode::BAD_REQUEST, "body");
    };
    let events = quality::files_events::parse(&value);
    match quality::files_events::receive(&r.pool, &events).await {
        Ok(new) => {
            tracing::debug!(events = events.len(), new, "file events received");
            StatusCode::OK.into_response()
        }
        Err(e) => {
            // The lake keeps the event and delivers it again.
            tracing::warn!("file events not kept: {e}");
            refused(StatusCode::SERVICE_UNAVAILABLE, "store")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn receiver() -> Receiver {
        Receiver {
            pool: sqlx::postgres::PgPoolOptions::new()
                .connect_lazy("postgres://nobody@localhost/none")
                .unwrap(),
            token: token("k"),
            machine_dir: std::env::temp_dir().join("qd-no-lists"),
        }
    }

    #[tokio::test]
    async fn only_a_lake_machine_with_the_token_passes() {
        let r = receiver();
        let mut h = HeaderMap::new();
        assert_eq!(not_the_lake(&r, &h), Some("certificate"));
        h.insert(
            "x-forwarded-tls-client-cert-info",
            "Subject%3D%22O%3Dqd%2COU%3Dupdater%2CCN%3Dm%22"
                .parse()
                .unwrap(),
        );
        assert_eq!(not_the_lake(&r, &h), Some("certificate"));
        h.insert(
            "x-forwarded-tls-client-cert-info",
            "Subject%3D%22O%3Dqd%2COU%3Dlake%2CCN%3Dlake-1%22"
                .parse()
                .unwrap(),
        );
        // No certificate to read for the lists: refused.
        assert_eq!(not_the_lake(&r, &h), Some("certificate"));
    }

    #[test]
    fn the_token_is_the_keys_and_compared_whole() {
        assert_eq!(token("k"), token("k"));
        assert_ne!(token("k"), token("l"));
        assert_eq!(token("k").len(), 64);
        assert!(same(b"abc", b"abc"));
        assert!(!same(b"abc", b"abd"));
        assert!(!same(b"abc", b"ab"));
    }
}

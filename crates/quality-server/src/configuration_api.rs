//! An entity's configuration release (quality-sdk decision 0024, core
//! decisions 0096 and 0107), as the update agent hands it to the module
//! that consumes `catalog` (its manifest's `configuration:`), on the
//! module's route of the internal entry point
//! (`/modules/quality/updater/v1/configuration…`, Traefik takes the prefix
//! off), with the agent's machine certificate (`OU=updater`), which
//! Traefik verified and passes as `X-Forwarded-Tls-Client-Cert-Info`:
//!
//! | Call | Does |
//! | --- | --- |
//! | `PUT /updater/v1/configuration/{version}` | the release checked whole, landed on an empty `main` or as a draft (`dry_run`: checked only) |
//! | `GET /updater/v1/configuration` | the releases and their states, the last compile check of `main` |
//! | `PUT /updater/v1/configuration/{version}/dashboards` | what the dashboards' module imported |
//!
//! and the agent's decisions on a draft (`qd config approve|resolve|discard`),
//! [`crate::configuration_decide`]'s.
//!
//! Each step is recorded in the core's audit chain under the agent's
//! machine: versions, states, reason classes; never a file's text. No body
//! is logged.

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, put};
use axum::{Extension, Json, Router};
use quality::config_release::flow::{self, ReleaseCatalog};
use quality::config_release::{ReleaseStore, Submission};
use reqwest::Method;
use serde_json::{json, Value};

use crate::core::Core;

/// The largest release taken: a package's 16 MiB of files, as JSON.
const BODY_LIMIT: usize = 24 * 1024 * 1024;

/// The header Traefik writes the verified client certificate's subject in.
const CLIENT_CERT_INFO: &str = "x-forwarded-tls-client-cert-info";

/// The organisation every machine certificate of an installation names.
const ORGANISATION: &str = "qd";

/// The update agent's role.
const UPDATER: &str = "updater";

#[derive(Clone)]
struct Releases {
    catalog: Arc<dyn ReleaseCatalog>,
    store: ReleaseStore,
    core: Arc<Core>,
}

/// The agent's machine, as its certificate names it.
#[derive(Clone)]
pub(crate) struct Updater(pub(crate) String);

/// The routes, for the update agent's certificate alone.
pub(crate) fn routes(
    catalog: Arc<dyn ReleaseCatalog>,
    store: ReleaseStore,
    core: Arc<Core>,
) -> Router {
    Router::new()
        .route(
            "/updater/v1/configuration/{version}",
            put(receive).layer(DefaultBodyLimit::max(BODY_LIMIT)),
        )
        .route("/updater/v1/configuration", get(overview))
        .route(
            "/updater/v1/configuration/{version}/dashboards",
            put(dashboards),
        )
        .with_state(Releases {
            catalog: catalog.clone(),
            store: store.clone(),
            core: core.clone(),
        })
        .merge(crate::configuration_decide::routes(
            catalog,
            store,
            Arc::new(crate::configuration_decide::CoreAudit(core)),
        ))
        .layer(axum::middleware::from_fn(require_updater))
}

fn refused(status: StatusCode, error: &str) -> Response {
    (status, Json(json!({ "error": error }))).into_response()
}

/// Only the update agent's certificate passes.
pub(crate) async fn require_updater(mut request: Request, next: Next) -> Response {
    match machine(request.headers()) {
        Some((role, name)) if role == UPDATER => {
            request.extensions_mut().insert(Updater(name));
            next.run(request).await
        }
        _ => refused(StatusCode::FORBIDDEN, "the update agent's certificate only"),
    }
}

/// The role and name of the one verified certificate in `headers`.
pub(crate) fn machine(headers: &HeaderMap) -> Option<(String, String)> {
    let mut values = headers.get_all(CLIENT_CERT_INFO).iter();
    let (Some(value), None) = (values.next(), values.next()) else {
        return None;
    };
    let decoded = percent_decode(value.to_str().ok()?.trim())?;
    let rest = decoded.strip_prefix("Subject=\"")?;
    let (subject, _) = rest.split_once('"')?;
    let (mut org, mut role, mut name) = (None, None, None);
    for part in subject.split(',') {
        let (key, value) = part.split_once('=')?;
        let slot = match key {
            "O" => &mut org,
            "OU" => &mut role,
            "CN" => &mut name,
            _ => return None,
        };
        let plain = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_');
        if slot.is_some() || value.is_empty() || !value.bytes().all(plain) {
            return None;
        }
        *slot = Some(value.to_string());
    }
    (org.as_deref() == Some(ORGANISATION)).then_some((role?, name?))
}

pub(crate) fn percent_decode(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// One entry in the core's audit chain; a failure is logged.
async fn record(r: &Releases, by: &Updater, event: &str, resource: String) {
    record_as(r, by, (event, "quality:Configuration"), resource).await;
}

/// One entry of `action` in the core's audit chain; a failure is logged.
async fn record_as(r: &Releases, by: &Updater, (event, action): (&str, &str), resource: String) {
    let body = json!({ "event": event, "service_account": by.0, "action": action,
                       "resource": resource, "ip": "updater" });
    if let Err(e) = r.core.call(Method::POST, "/v1/audit", Some(&body)).await {
        tracing::warn!("updater/v1 configuration: the audit could not be recorded: {e}");
    }
}

fn failed(e: flow::FlowError) -> String {
    match e {
        flow::FlowError::Refused(code) => code.to_string(),
        flow::FlowError::Unavailable(why) => why,
    }
}

/// `PUT /updater/v1/configuration/{version}`.
async fn receive(
    State(r): State<Releases>,
    Extension(by): Extension<Updater>,
    Path(version): Path<String>,
    body: Bytes,
) -> Response {
    let Ok(body) = serde_json::from_slice::<Value>(&body) else {
        return refused(StatusCode::BAD_REQUEST, "not a configuration release");
    };
    let dry_run = body["dry_run"].as_bool().unwrap_or(false);
    let answer = match serde_json::from_value::<Submission>(body) {
        Ok(s) => match flow::receive(r.catalog.as_ref(), &r.store, &version, &s).await {
            Ok(answer) => answer,
            Err(e) => {
                tracing::error!(error = %failed(e), "updater/v1 configuration");
                return refused(StatusCode::SERVICE_UNAVAILABLE, "unavailable");
            }
        },
        Err(_) => json!({ "version": version, "state": "refused",
                          "reason": "malformed: not a configuration release" }),
    };
    if !dry_run {
        let version: String = version.chars().take(64).collect();
        let state = answer["state"].as_str().unwrap_or_default();
        let resource = match state {
            "refused" => format!(
                "configuration/{version}/refused/{}",
                answer["reason"]
                    .as_str()
                    .unwrap_or_default()
                    .chars()
                    .take(64)
                    .collect::<String>()
            ),
            _ => format!("configuration/{version}/{state}"),
        };
        record(&r, &by, "changed", resource).await;
        if state == "applied" {
            for (resource, replaced) in
                quality::files_layouts_declared::apply_logged(r.store.pool(), None).await
            {
                let event = if replaced { "changed" } else { "created" };
                record_as(&r, &by, (event, quality::source_api::MANAGE), resource).await;
            }
        }
    }
    Json(answer).into_response()
}

/// `GET /updater/v1/configuration`.
async fn overview(State(r): State<Releases>) -> Response {
    let releases = r.store.list(20).await;
    let check = r.store.last_check().await;
    match (releases, check) {
        (Ok(releases), Ok(check)) => {
            Json(json!({ "releases": releases, "compatibility": check })).into_response()
        }
        (Err(e), _) | (_, Err(e)) => {
            tracing::error!("updater/v1 configuration: {e}");
            refused(StatusCode::SERVICE_UNAVAILABLE, "unavailable")
        }
    }
}

/// `PUT /updater/v1/configuration/{version}/dashboards`.
async fn dashboards(
    State(r): State<Releases>,
    Extension(by): Extension<Updater>,
    Path(version): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    let sha256 = body["sha256"].as_str().unwrap_or_default().to_string();
    match r.store.dashboards(&version, &sha256, &body).await {
        Ok(true) => {
            let resource = format!(
                "configuration/{}/dashboards",
                version.chars().take(64).collect::<String>()
            );
            record(&r, &by, "changed", resource).await;
            StatusCode::NO_CONTENT.into_response()
        }
        Ok(false) => refused(StatusCode::NOT_FOUND, "no such release"),
        Err(e) => {
            tracing::error!("updater/v1 configuration dashboards: {e}");
            refused(StatusCode::SERVICE_UNAVAILABLE, "unavailable")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn headers(value: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(CLIENT_CERT_INFO, HeaderValue::from_str(value).unwrap());
        h
    }

    #[test]
    fn only_one_machine_of_the_installation_is_read() {
        let updater =
            "Subject%3D%22O%3Dqd%2COU%3Dupdater%2CCN%3Dqd-master%22%3BSerialNumber%3D%221%22";
        assert_eq!(
            machine(&headers(updater)),
            Some(("updater".into(), "qd-master".into()))
        );
        let other = "Subject%3D%22O%3Dacme%2COU%3Dupdater%2CCN%3Dx%22";
        assert_eq!(machine(&headers(other)), None);
        assert_eq!(machine(&HeaderMap::new()), None);
    }
}

//! A configuration release decided by the update agent (`sudo qd config
//! approve|resolve|discard` on the master), with its machine certificate
//! (`OU=updater`, checked by [`crate::configuration_api`]'s layer), on
//! `/modules/quality/updater/v1/configuration…`. The same steps as the
//! people's routes ([`quality::config_release_api`]), with the same
//! checks and refusals (`not_found`, `not_pending`, `conflicts_open`,
//! `stale`, `no_conflict`, `uncompiled`, …); no person's session is needed
//! on the master.
//!
//! | Call | Does |
//! | --- | --- |
//! | `POST …/configuration/{version}/approve` | the draft approved whole |
//! | `PUT …/configuration/{version}/conflicts/{dataset}/{file}` | one conflict: `{"choice": "release" \| "local"}` |
//! | `DELETE …/configuration/{version}` | the draft discarded |
//!
//! The listing (`GET …/configuration`) is [`crate::configuration_api`]'s.
//! Each body may name the `operator` (the local user who ran `qd`): it is
//! written beside the agent's machine as who decided, and in the core's
//! audit chain, recorded under the agent's machine. A release's own text
//! (`edit`) is the people's only.

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, post, put};
use axum::{Extension, Json, Router};
use quality::config_release::flow::{self, Choice, FlowError, ReleaseCatalog};
use quality::config_release::ReleaseStore;
use reqwest::Method;
use serde_json::{json, Value};

use crate::configuration_api::Updater;
use crate::core::Core;

const APPROVE: &str = "quality:ApproveRules";
const MANAGE: &str = "quality:ManageDatasets";

/// Where an entry of the core's audit chain goes.
#[async_trait::async_trait]
pub(crate) trait Audit: Send + Sync {
    async fn record(&self, body: Value) -> Result<(), String>;
}

/// The core's `/v1/audit`.
pub(crate) struct CoreAudit(pub(crate) Arc<Core>);

#[async_trait::async_trait]
impl Audit for CoreAudit {
    async fn record(&self, body: Value) -> Result<(), String> {
        self.0
            .call(Method::POST, "/v1/audit", Some(&body))
            .await
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

#[derive(Clone)]
struct Decide {
    catalog: Arc<dyn ReleaseCatalog>,
    store: ReleaseStore,
    audit: Arc<dyn Audit>,
}

/// The routes, behind [`crate::configuration_api`]'s updater check.
pub(crate) fn routes(
    catalog: Arc<dyn ReleaseCatalog>,
    store: ReleaseStore,
    audit: Arc<dyn Audit>,
) -> Router {
    Router::new()
        .route("/updater/v1/configuration/{version}", delete(discard))
        .route("/updater/v1/configuration/{version}/approve", post(approve))
        .route(
            "/updater/v1/configuration/{version}/conflicts/{dataset}/{file}",
            put(resolve),
        )
        .with_state(Decide {
            catalog,
            store,
            audit,
        })
}

fn refused(status: StatusCode, error: &str) -> Response {
    (status, Json(json!({ "error": error }))).into_response()
}

/// A refusal as the people's routes answer it.
fn failed(e: FlowError) -> Response {
    match e {
        FlowError::Refused("not_found") => refused(StatusCode::NOT_FOUND, "not_found"),
        FlowError::Refused(code) => refused(StatusCode::CONFLICT, code),
        FlowError::Unavailable(why) if why.starts_with("uncompiled") => (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({ "error": "uncompiled", "detail": why })),
        )
            .into_response(),
        FlowError::Unavailable(why) => {
            tracing::error!("updater/v1 configuration: {why}");
            refused(StatusCode::SERVICE_UNAVAILABLE, "catalog_unavailable")
        }
    }
}

/// The body's `operator`, if it is a plain name (letters, digits, `.`,
/// `_`, `-`, `@`; at most 64): anything else is left out.
fn operator(body: &Value) -> Option<String> {
    let name = body["operator"].as_str()?.trim();
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '@');
    (!name.is_empty() && name.len() <= 64 && name.chars().all(plain)).then(|| name.to_string())
}

/// An optional JSON body: empty is `{}`; anything else not JSON is refused.
fn parsed(body: &Bytes) -> Option<Value> {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Some(json!({}));
    }
    serde_json::from_slice(body).ok()
}

/// The account a step is written under (the catalog's author, the
/// release's `decided_by`): the agent's machine.
fn account(by: &Updater) -> String {
    format!("updater/{}", by.0)
}

/// Who decided: the agent's machine and, if named, its operator.
fn decided_by(by: &Updater, operator: Option<&str>) -> String {
    match operator {
        Some(o) => format!("{} ({o})", account(by)),
        None => account(by),
    }
}

impl Decide {
    async fn record(
        &self,
        by: &Updater,
        operator: Option<&str>,
        (event, action): (&str, &str),
        resource: String,
    ) {
        let user_agent = match operator {
            Some(o) => format!("qd config (operator {o})"),
            None => "qd config".to_string(),
        };
        let body = json!({ "event": event, "service_account": by.0, "action": action,
                           "resource": resource, "ip": "updater", "user_agent": user_agent });
        if let Err(e) = self.audit.record(body).await {
            tracing::warn!("updater/v1 configuration: the audit could not be recorded: {e}");
        }
    }

    /// Writes who decided once a decision is made; a failure is logged.
    async fn decided(&self, version: &str, by: &Updater, operator: Option<&str>) {
        if operator.is_none() {
            return;
        }
        if let Err(e) = self
            .store
            .decided_by(version, &decided_by(by, operator))
            .await
        {
            tracing::warn!("updater/v1 configuration: who decided: {e}");
        }
    }
}

fn short(version: &str) -> String {
    version.chars().take(64).collect()
}

/// `POST …/{version}/approve`: `{"commit": main}`.
async fn approve(
    State(d): State<Decide>,
    Extension(by): Extension<Updater>,
    Path(version): Path<String>,
    body: Bytes,
) -> Response {
    let Some(body) = parsed(&body) else {
        return refused(StatusCode::BAD_REQUEST, "not JSON");
    };
    let op = operator(&body);
    match flow::approve(d.catalog.as_ref(), &d.store, &version, &account(&by)).await {
        Ok(main) => {
            d.decided(&version, &by, op.as_deref()).await;
            let resource = format!("configuration/{}", short(&version));
            d.record(&by, op.as_deref(), ("approved", APPROVE), resource)
                .await;
            let pool = d.store.pool();
            for (resource, replaced) in
                quality::files_layouts_declared::apply_logged(pool, None).await
            {
                let event = if replaced { "changed" } else { "created" };
                let action = quality::source_api::MANAGE;
                d.record(&by, op.as_deref(), (event, action), resource)
                    .await;
            }
            Json(json!({ "commit": main })).into_response()
        }
        Err(e) => failed(e),
    }
}

/// `PUT …/{version}/conflicts/{dataset}/{file}`: `{"conflicts": [open]}`.
async fn resolve(
    State(d): State<Decide>,
    Extension(by): Extension<Updater>,
    Path((version, dataset, file)): Path<(String, String, String)>,
    body: Bytes,
) -> Response {
    let Some(body) = parsed(&body) else {
        return refused(StatusCode::BAD_REQUEST, "not JSON");
    };
    let choice = match body["choice"].as_str() {
        Some("release") => Choice::Release,
        Some("local") => Choice::Local,
        _ => return refused(StatusCode::BAD_REQUEST, "choice"),
    };
    let op = operator(&body);
    let done = flow::resolve(
        d.catalog.as_ref(),
        &d.store,
        &version,
        (&dataset, &file),
        choice,
        &account(&by),
    )
    .await;
    match done {
        Ok(open) => {
            let resource = format!("configuration/{}", short(&version));
            d.record(&by, op.as_deref(), ("changed", APPROVE), resource)
                .await;
            Json(json!({ "conflicts": open })).into_response()
        }
        Err(e) => failed(e),
    }
}

/// `DELETE …/{version}`: 204.
async fn discard(
    State(d): State<Decide>,
    Extension(by): Extension<Updater>,
    Path(version): Path<String>,
    body: Bytes,
) -> Response {
    let Some(body) = parsed(&body) else {
        return refused(StatusCode::BAD_REQUEST, "not JSON");
    };
    let op = operator(&body);
    match flow::discard(d.catalog.as_ref(), &d.store, &version, &account(&by)).await {
        Ok(()) => {
            d.decided(&version, &by, op.as_deref()).await;
            let resource = format!("configuration/{}", short(&version));
            d.record(&by, op.as_deref(), ("deleted", MANAGE), resource)
                .await;
            StatusCode::NO_CONTENT.into_response()
        }
        Err(e) => failed(e),
    }
}

#[cfg(test)]
#[path = "configuration_decide_tests.rs"]
mod tests;

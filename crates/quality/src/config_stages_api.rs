//! A configuration release loaded in stages from the core's Settings (core
//! decision 0114), in the module's `user_router`:
//!
//! | Call | Needs, on every dataset of the release |
//! | --- | --- |
//! | `GET /quality/configuration/{version}/stages` | `quality:ViewRules` |
//! | `POST /quality/configuration/{version}/stages/plan` | `quality:ViewRules` |
//! | `POST /quality/configuration/{version}/stages` | `quality:ApproveRules` and `quality:ManageDatasets` (and `quality:ManageSources` on each source or layout chosen) |
//! | `POST …/stages/finish`, `…/stages/abandon`, `…/stages/undo` | the same |
//! | `PUT …/stages/conflicts/{dataset}/{file}` | the same |
//! | `PUT /quality/configuration/{version}/items` | the same |
//!
//! Every change is audited (`configuration/<version>/stage/<n>`), names
//! only: never a file's text.

use std::collections::BTreeSet;
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Extension, Json, Router};
use contracts::{AuditEntry, Caller, Change};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::config_release::flow::{Choice, FlowError, ReleaseCatalog};
use crate::config_release::{stages, ReleaseStore};
use crate::draft_api::{APPROVE, MANAGE, VIEW};
use crate::refusal::refuse;

#[derive(Clone)]
struct Api {
    catalog: Arc<dyn ReleaseCatalog>,
    store: ReleaseStore,
}

/// The routes.
pub fn routes(catalog: Arc<dyn ReleaseCatalog>, store: ReleaseStore) -> Router {
    let base = "/quality/configuration/{version}";
    Router::new()
        .route(&format!("{base}/stages"), get(view).post(load))
        .route(&format!("{base}/stages/plan"), post(plan))
        .route(&format!("{base}/stages/finish"), post(finish))
        .route(&format!("{base}/stages/abandon"), post(abandon))
        .route(&format!("{base}/stages/undo"), post(undo))
        .route(
            &format!("{base}/stages/conflicts/{{dataset}}/{{file}}"),
            put(resolve),
        )
        .route(&format!("{base}/items"), put(items))
        .with_state(Api { catalog, store })
}

#[derive(Deserialize)]
struct Chosen {
    items: Vec<String>,
    /// With `PUT …/items`: set aside (`true`) or back to pending.
    #[serde(default)]
    set_aside: bool,
}

#[derive(Deserialize)]
struct ChoiceBody {
    choice: String,
    #[serde(default)]
    yaml: Option<String>,
}

fn failed(e: FlowError) -> Response {
    match e {
        FlowError::Refused("not_found") => refuse(StatusCode::NOT_FOUND, "not_found"),
        FlowError::Refused(code) => refuse(StatusCode::CONFLICT, code),
        FlowError::Unavailable(why) => {
            tracing::error!("configuration stages: {why}");
            refuse(StatusCode::SERVICE_UNAVAILABLE, "catalog_unavailable")
        }
    }
}

/// Whether the caller may do `actions` on every dataset of the release.
async fn allowed(
    api: &Api,
    caller: &Caller,
    version: &str,
    actions: &[&str],
) -> Result<(), Box<Response>> {
    let r = api
        .store
        .get(version)
        .await
        .map_err(|e| Box::new(failed(e.into())))?
        .ok_or_else(|| Box::new(refuse(StatusCode::NOT_FOUND, "not_found")))?;
    let ok = r.datasets.iter().all(|d| {
        actions.iter().all(|a| {
            let resource = if *a == MANAGE {
                format!("dataset/{d}")
            } else {
                format!("catalog/{d}")
            };
            caller.can(a, &resource)
        })
    });
    if ok {
        Ok(())
    } else {
        Err(Box::new(refuse(StatusCode::FORBIDDEN, "forbidden")))
    }
}

/// The sources a choice changes (sources, layouts) the caller may not
/// manage: refused.
fn sources_allowed(caller: &Caller, chosen: &BTreeSet<String>) -> Result<(), Box<Response>> {
    let denied = chosen.iter().any(|id| {
        let source = id.strip_prefix("source:").or_else(|| {
            id.strip_prefix("layout:")
                .map(|r| r.split('/').next().unwrap_or(r))
        });
        source.is_some_and(|s| !caller.can(crate::source_api::MANAGE, &format!("source/{s}")))
    });
    if denied {
        Err(Box::new(refuse(StatusCode::FORBIDDEN, "forbidden")))
    } else {
        Ok(())
    }
}

async fn audit(
    caller: &Caller,
    version: &str,
    what: String,
    change: Change,
) -> Result<(), Box<Response>> {
    let entry = AuditEntry {
        action: APPROVE,
        resource: format!("configuration/{version}/{what}"),
        change,
    };
    caller
        .audit(entry)
        .await
        .map_err(|e| Box::new(failed(FlowError::Unavailable(e))))
}

fn request_id(headers: &HeaderMap) -> Option<String> {
    headers
        .get("x-request-id")
        .and_then(|v| v.to_str().ok())
        .filter(|v| (1..=128).contains(&v.len()))
        .map(str::to_string)
}

async fn view(
    State(api): State<Api>,
    Extension(caller): Extension<Caller>,
    Path(version): Path<String>,
) -> Response {
    if let Err(r) = allowed(&api, &caller, &version, &[VIEW]).await {
        return *r;
    }
    match stages::view(api.catalog.as_ref(), &api.store, &version).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => failed(e),
    }
}

async fn plan(
    State(api): State<Api>,
    Extension(caller): Extension<Caller>,
    Path(version): Path<String>,
    Json(body): Json<Chosen>,
) -> Response {
    if let Err(r) = allowed(&api, &caller, &version, &[VIEW]).await {
        return *r;
    }
    let chosen: BTreeSet<String> = body.items.into_iter().collect();
    match stages::plan(api.catalog.as_ref(), &api.store, &version, &chosen).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => failed(e),
    }
}

/// The answer of a stage step: `refused` → 409 with why, else 200.
async fn answered(caller: &Caller, version: &str, v: Value) -> Response {
    let state = v["state"].as_str().unwrap_or_default().to_string();
    if state == "refused" {
        let mut body = v["refused"].clone();
        if body.get("error").is_none() {
            body["error"] = json!("refused");
        }
        return (StatusCode::CONFLICT, Json(body)).into_response();
    }
    let stage = v["stage"].as_i64().unwrap_or_default();
    let change = match state.as_str() {
        "loaded" => Change::Approved,
        "undone" | "abandoned" => Change::Deleted,
        _ => Change::Changed,
    };
    match audit(caller, version, format!("stage/{stage}/{state}"), change).await {
        Ok(()) => Json(v).into_response(),
        Err(r) => *r,
    }
}

async fn load(
    State(api): State<Api>,
    Extension(caller): Extension<Caller>,
    Path(version): Path<String>,
    headers: HeaderMap,
    Json(body): Json<Chosen>,
) -> Response {
    if let Err(r) = allowed(&api, &caller, &version, &[APPROVE, MANAGE]).await {
        return *r;
    }
    let chosen: BTreeSet<String> = body.items.into_iter().collect();
    if let Err(r) = sources_allowed(&caller, &chosen) {
        return *r;
    }
    let id = request_id(&headers);
    let who = (caller.account.as_str(), id.as_deref());
    match stages::load(api.catalog.as_ref(), &api.store, &version, &chosen, who).await {
        Ok(v) => answered(&caller, &version, v).await,
        Err(e) => failed(e),
    }
}

async fn finish(
    State(api): State<Api>,
    Extension(caller): Extension<Caller>,
    Path(version): Path<String>,
) -> Response {
    if let Err(r) = allowed(&api, &caller, &version, &[APPROVE, MANAGE]).await {
        return *r;
    }
    match stages::finish(api.catalog.as_ref(), &api.store, &version, &caller.account).await {
        Ok(v) => answered(&caller, &version, v).await,
        Err(e) => failed(e),
    }
}

async fn abandon(
    State(api): State<Api>,
    Extension(caller): Extension<Caller>,
    Path(version): Path<String>,
) -> Response {
    if let Err(r) = allowed(&api, &caller, &version, &[APPROVE, MANAGE]).await {
        return *r;
    }
    match stages::abandon(api.catalog.as_ref(), &api.store, &version, &caller.account).await {
        Ok(v) => answered(&caller, &version, v).await,
        Err(e) => failed(e),
    }
}

async fn undo(
    State(api): State<Api>,
    Extension(caller): Extension<Caller>,
    Path(version): Path<String>,
) -> Response {
    if let Err(r) = allowed(&api, &caller, &version, &[APPROVE, MANAGE]).await {
        return *r;
    }
    match stages::undo(api.catalog.as_ref(), &api.store, &version, &caller.account).await {
        Ok(v) => answered(&caller, &version, v).await,
        Err(e) => failed(e),
    }
}

async fn resolve(
    State(api): State<Api>,
    Extension(caller): Extension<Caller>,
    Path((version, dataset, file)): Path<(String, String, String)>,
    Json(body): Json<ChoiceBody>,
) -> Response {
    if let Err(r) = allowed(&api, &caller, &version, &[APPROVE, MANAGE]).await {
        return *r;
    }
    let choice = match body.choice.as_str() {
        "local" => Choice::Local,
        "release" => Choice::Release,
        "edit" => Choice::Edit(body.yaml),
        _ => return refuse(StatusCode::BAD_REQUEST, "choice"),
    };
    let at = (dataset.as_str(), file.as_str());
    let catalog = api.catalog.as_ref();
    match stages::resolve(catalog, &api.store, &version, at, choice, &caller.account).await {
        Ok(open) => {
            let what = format!("conflict/{dataset}/{file}/{}", body.choice);
            match audit(&caller, &version, what, Change::Changed).await {
                Ok(()) => Json(json!({ "conflicts": open })).into_response(),
                Err(r) => *r,
            }
        }
        Err(e) => failed(e),
    }
}

async fn items(
    State(api): State<Api>,
    Extension(caller): Extension<Caller>,
    Path(version): Path<String>,
    Json(body): Json<Chosen>,
) -> Response {
    if let Err(r) = allowed(&api, &caller, &version, &[APPROVE, MANAGE]).await {
        return *r;
    }
    let chosen: BTreeSet<String> = body.items.into_iter().collect();
    let aside = body.set_aside;
    let catalog = api.catalog.as_ref();
    match stages::set_aside(
        catalog,
        &api.store,
        &version,
        &chosen,
        aside,
        &caller.account,
    )
    .await
    {
        Ok(v) => {
            let what = if aside {
                "items/set-aside"
            } else {
                "items/pending"
            };
            match audit(&caller, &version, what.into(), Change::Changed).await {
                Ok(()) => Json(v).into_response(),
                Err(r) => *r,
            }
        }
        Err(e) => failed(e),
    }
}

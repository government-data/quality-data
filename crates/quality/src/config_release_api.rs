//! An entity's configuration releases for people (core decision 0096), in
//! the module's `user_router`:
//!
//! | Call | Needs, on every dataset of the release |
//! | --- | --- |
//! | `GET /quality/configuration` | `quality:ViewRules` (releases not seen whole are left out) |
//! | `GET /quality/configuration/{version}` | `quality:ViewRules` |
//! | `PUT /quality/configuration/{version}/conflicts/{dataset}/{file}` | `quality:ApproveRules` and `quality:ManageDatasets` |
//! | `POST /quality/configuration/{version}/approve` | the same |
//! | `POST /quality/configuration/{version}/restore` | the same |
//! | `DELETE /quality/configuration/{version}` | `quality:ManageDatasets` |
//!
//! A release is approved or discarded whole; every decision is audited.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Extension, Json, Router};
use contracts::{AuditEntry, Caller, Change};
use serde::Deserialize;
use serde_json::json;

use crate::config_release::flow::{self, Choice, FlowError, ReleaseCatalog, UPSTREAM};
use crate::config_release::{Record, ReleaseStore};
use crate::draft_api::{APPROVE, MANAGE, VIEW};
use crate::refusal::refuse;

#[derive(Clone)]
struct Api {
    catalog: Arc<dyn ReleaseCatalog>,
    store: ReleaseStore,
}

/// The routes.
pub fn routes(catalog: Arc<dyn ReleaseCatalog>, store: ReleaseStore) -> Router {
    Router::new()
        .route("/quality/configuration", get(list))
        .route(
            "/quality/configuration/{version}",
            get(read).delete(discard),
        )
        .route(
            "/quality/configuration/{version}/conflicts/{dataset}/{file}",
            put(resolve),
        )
        .route("/quality/configuration/{version}/approve", post(approve))
        .route("/quality/configuration/{version}/restore", post(restore))
        .with_state(Api { catalog, store })
}

fn may(caller: &Caller, r: &Record, actions: &[&str]) -> bool {
    r.datasets.iter().all(|d| {
        actions.iter().all(|a| {
            let resource = if *a == MANAGE {
                format!("dataset/{d}")
            } else {
                format!("catalog/{d}")
            };
            caller.can(a, &resource)
        })
    })
}

fn failed(e: FlowError) -> Response {
    match e {
        FlowError::Refused("not_found") => refuse(StatusCode::NOT_FOUND, "not_found"),
        FlowError::Refused(code) => refuse(StatusCode::CONFLICT, code),
        FlowError::Unavailable(why) if why.starts_with("uncompiled") => (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({ "error": "uncompiled", "detail": why })),
        )
            .into_response(),
        FlowError::Unavailable(why) => {
            tracing::error!("configuration: {why}");
            refuse(StatusCode::SERVICE_UNAVAILABLE, "catalog_unavailable")
        }
    }
}

/// The release `version`, if the caller may do `actions` on all of it.
async fn release(
    api: &Api,
    caller: &Caller,
    version: &str,
    actions: &[&str],
) -> Result<Record, Box<Response>> {
    let r = api
        .store
        .get(version)
        .await
        .map_err(|e| Box::new(failed(e.into())))?
        .ok_or_else(|| Box::new(refuse(StatusCode::NOT_FOUND, "not_found")))?;
    if !may(caller, &r, actions) {
        return Err(Box::new(refuse(StatusCode::FORBIDDEN, "forbidden")));
    }
    Ok(r)
}

async fn audit(
    caller: &Caller,
    action: &'static str,
    version: &str,
    change: Change,
) -> Result<(), Box<Response>> {
    let entry = AuditEntry {
        action,
        resource: format!("configuration/{version}"),
        change,
    };
    caller
        .audit(entry)
        .await
        .map_err(|e| Box::new(failed(FlowError::Unavailable(e))))
}

/// The releases, newest first, and the last compile check of `main`.
async fn list(State(api): State<Api>, Extension(caller): Extension<Caller>) -> Response {
    let (releases, check) = match (api.store.list(50).await, api.store.last_check().await) {
        (Ok(r), Ok(c)) => (r, c),
        (Err(e), _) | (_, Err(e)) => return failed(e.into()),
    };
    let seen: Vec<&Record> = releases
        .iter()
        .filter(|r| may(&caller, r, &[VIEW]))
        .collect();
    Json(json!({ "releases": seen, "compatibility": check })).into_response()
}

/// A release, with each conflict's two texts: the installation's (`main`)
/// and the release's.
async fn read(
    State(api): State<Api>,
    Extension(caller): Extension<Caller>,
    Path(version): Path<String>,
) -> Response {
    let r = match release(&api, &caller, &version, &[VIEW]).await {
        Ok(r) => r,
        Err(refused) => return *refused,
    };
    let mut conflicts = Vec::new();
    for c in &r.conflicts {
        let text = |reference: &'static str| {
            let api = api.clone();
            let (dataset, file) = (c.dataset.clone(), c.file.clone());
            async move {
                let files = api.catalog.files_at(reference, &dataset).await?;
                Ok::<_, String>(files.and_then(|(mapping, rules)| {
                    if file == "mapping" {
                        Some(mapping)
                    } else {
                        rules.into_iter().find(|(f, _)| *f == file).map(|(_, y)| y)
                    }
                }))
            }
        };
        match (text("main").await, text(UPSTREAM).await) {
            (Ok(local), Ok(release)) => conflicts.push(json!({
                "dataset": c.dataset, "file": c.file, "local": local, "release": release })),
            (Err(e), _) | (_, Err(e)) => return failed(FlowError::Unavailable(e)),
        }
    }
    Json(json!({ "release": r, "conflicts": conflicts })).into_response()
}

#[derive(Deserialize)]
struct ChoiceBody {
    /// `local`, `release` or `edit`.
    choice: String,
    /// With `edit`: the file's text; `null` deletes it.
    #[serde(default)]
    yaml: Option<String>,
}

/// Chooses one conflict's file.
async fn resolve(
    State(api): State<Api>,
    Extension(caller): Extension<Caller>,
    Path((version, dataset, file)): Path<(String, String, String)>,
    Json(body): Json<ChoiceBody>,
) -> Response {
    if let Err(refused) = release(&api, &caller, &version, &[APPROVE, MANAGE]).await {
        return *refused;
    }
    let choice = match body.choice.as_str() {
        "local" => Choice::Local,
        "release" => Choice::Release,
        "edit" => Choice::Edit(body.yaml),
        _ => return refuse(StatusCode::BAD_REQUEST, "choice"),
    };
    let done = flow::resolve(
        api.catalog.as_ref(),
        &api.store,
        &version,
        (&dataset, &file),
        choice,
        &caller.account,
    )
    .await;
    match done {
        Ok(open) => match audit(&caller, APPROVE, &version, Change::Changed).await {
            Ok(()) => Json(json!({ "conflicts": open })).into_response(),
            Err(r) => *r,
        },
        Err(e) => failed(e),
    }
}

/// Approves a release's draft whole.
async fn approve(
    State(api): State<Api>,
    Extension(caller): Extension<Caller>,
    Path(version): Path<String>,
) -> Response {
    if let Err(refused) = release(&api, &caller, &version, &[APPROVE, MANAGE]).await {
        return *refused;
    }
    match flow::approve(api.catalog.as_ref(), &api.store, &version, &caller.account).await {
        Ok(main) => match audit(&caller, APPROVE, &version, Change::Approved).await {
            Ok(()) => {
                let pool = api.store.pool();
                for (resource, replaced) in
                    crate::files_layouts_declared::apply_logged(pool, None).await
                {
                    let change = if replaced {
                        Change::Changed
                    } else {
                        Change::Created
                    };
                    let entry = AuditEntry {
                        action: crate::source_api::MANAGE,
                        resource,
                        change,
                    };
                    if let Err(e) = caller.audit(entry).await {
                        tracing::warn!("a release's layout: the audit could not be recorded: {e}");
                    }
                }
                Json(json!({ "commit": main })).into_response()
            }
            Err(r) => *r,
        },
        Err(e) => failed(e),
    }
}

/// Restores what `main` had before an applied release.
async fn restore(
    State(api): State<Api>,
    Extension(caller): Extension<Caller>,
    Path(version): Path<String>,
) -> Response {
    if let Err(refused) = release(&api, &caller, &version, &[APPROVE, MANAGE]).await {
        return *refused;
    }
    match flow::restore(api.catalog.as_ref(), &api.store, &version, &caller.account).await {
        Ok(main) => match audit(&caller, APPROVE, &version, Change::Changed).await {
            Ok(()) => Json(json!({ "commit": main })).into_response(),
            Err(r) => *r,
        },
        Err(e) => failed(e),
    }
}

/// Discards a release's draft.
async fn discard(
    State(api): State<Api>,
    Extension(caller): Extension<Caller>,
    Path(version): Path<String>,
) -> Response {
    if let Err(refused) = release(&api, &caller, &version, &[MANAGE]).await {
        return *refused;
    }
    match flow::discard(api.catalog.as_ref(), &api.store, &version, &caller.account).await {
        Ok(()) => match audit(&caller, MANAGE, &version, Change::Deleted).await {
            Ok(()) => StatusCode::NO_CONTENT.into_response(),
            Err(r) => *r,
        },
        Err(e) => failed(e),
    }
}

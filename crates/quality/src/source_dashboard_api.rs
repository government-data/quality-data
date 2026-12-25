//! A source's quality dashboard's routes (decision 0116):
//!
//! | Route | Does |
//! |---|---|
//! | `GET /quality/sources/{source}/dashboard` | whether the check is on, and whether the caller may change it |
//! | `PUT /quality/sources/{source}/dashboard` | `{shown}`: the check written on `main` (the source's document's `dashboard:` line) |
//! | `GET /internal/quality/v1/source-dashboards` | the sources with it on and the datasets each maps ([`crate::source_dashboard::Document`]), for the analytics module's machine client |
//!
//! Reading asks `quality:ViewSources` on the source; writing
//! `quality:ManageSources`, audited `changed` on `source/<s>`. The internal
//! route takes a machine token of a module that requires `quality-results`
//! ([`crate::results_callers`]), as `dataset-catalogs`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{header::AUTHORIZATION, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Extension, Json, Router};
use contracts::{AuditEntry, Caller, Change};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgPool;
use utoipa::{OpenApi, ToSchema};

use crate::catalog::Catalog;
use crate::files_api::{refuse, unavailable};
use crate::load_watch::SourceDocuments;
use crate::machine_tokens::MachineTokens;
use crate::source_api::{MANAGE, VIEW};
use crate::source_dashboard::{self as sd, Document};

/// The internal route.
pub const PATH: &str = "/internal/quality/v1/source-dashboards";

/// The check, as the source's page reads it.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct SourceDashboardView {
    pub source: String,
    /// On: the analytics module keeps «Calidad · <fuente>».
    pub shown: bool,
    /// Its title.
    pub title: String,
    /// The caller may change it.
    pub manages: bool,
}

/// The check to write.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct SourceDashboardBody {
    pub shown: bool,
}

/// `main`'s commit after it was written.
#[derive(Debug, Serialize, ToSchema)]
pub struct SourceDashboardSaved {
    pub commit: String,
}

/// The routes' OpenAPI paths and schemas.
#[derive(Debug, OpenApi)]
#[openapi(
    paths(view, save),
    components(schemas(SourceDashboardView, SourceDashboardBody, SourceDashboardSaved))
)]
pub struct SourceDashboardDoc;

#[derive(Clone)]
struct Api {
    pool: PgPool,
    documents: Option<Arc<dyn SourceDocuments>>,
}

/// The people's routes.
pub fn routes(pool: PgPool, documents: Option<Arc<dyn SourceDocuments>>) -> Router {
    Router::new()
        .route("/quality/sources/{source}/dashboard", get(view).put(save))
        .with_state(Api { pool, documents })
}

fn resource(source: &str) -> String {
    format!("source/{source}")
}

async fn exists(pool: &PgPool, source: &str) -> Result<bool, sqlx::Error> {
    crate::source_store::exists(pool, source).await
}

/// Whether a source's quality dashboard is on.
#[utoipa::path(get, path = "/quality/sources/{source}/dashboard", operation_id = "quality_source_dashboard",
    tag = "sources", params(("source" = String, Path)),
    responses((status = 200, body = SourceDashboardView), (status = 403), (status = 404), (status = 503)))]
async fn view(
    State(api): State<Api>,
    Extension(caller): Extension<Caller>,
    Path(source): Path<String>,
) -> Response {
    if !caller.can(VIEW, &resource(&source)) {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    match exists(&api.pool, &source).await {
        Ok(true) => {}
        Ok(false) => return refuse(StatusCode::NOT_FOUND, "not_found"),
        Err(e) => return unavailable("source dashboard", &e),
    }
    let Some(docs) = &api.documents else {
        return refuse(StatusCode::SERVICE_UNAVAILABLE, "catalog_not_configured");
    };
    let doc = match docs.read(&source).await {
        Ok(d) => d,
        Err(e) => {
            tracing::warn!(source, cause = %e, "source dashboard: the catalog did not answer");
            return refuse(
                StatusCode::SERVICE_UNAVAILABLE,
                crate::refusal::catalog_code(&e),
            );
        }
    };
    Json(SourceDashboardView {
        shown: sd::shown(doc.as_deref()),
        title: sd::title(&source),
        manages: caller.can(MANAGE, &resource(&source)),
        source,
    })
    .into_response()
}

/// Turns a source's quality dashboard on or off, on `main`.
#[utoipa::path(put, path = "/quality/sources/{source}/dashboard", operation_id = "quality_save_source_dashboard",
    tag = "sources", params(("source" = String, Path)), request_body = SourceDashboardBody,
    responses((status = 200, body = SourceDashboardSaved), (status = 403), (status = 404), (status = 503)))]
async fn save(
    State(api): State<Api>,
    Extension(caller): Extension<Caller>,
    Path(source): Path<String>,
    Json(body): Json<SourceDashboardBody>,
) -> Response {
    if !caller.can(MANAGE, &resource(&source)) {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    match exists(&api.pool, &source).await {
        Ok(true) => {}
        Ok(false) => return refuse(StatusCode::NOT_FOUND, "not_found"),
        Err(e) => return unavailable("source dashboard", &e),
    }
    let Some(docs) = &api.documents else {
        return refuse(StatusCode::SERVICE_UNAVAILABLE, "catalog_not_configured");
    };
    let written = match docs.read(&source).await {
        Ok(d) => d.unwrap_or_default(),
        Err(e) => {
            tracing::warn!(source, cause = %e, "source dashboard: the catalog did not answer");
            return refuse(
                StatusCode::SERVICE_UNAVAILABLE,
                crate::refusal::catalog_code(&e),
            );
        }
    };
    let author = format!("{0} <{0}@accounts.invalid>", caller.account);
    let commit = match docs
        .write(&source, &sd::with_shown(&written, body.shown), &author)
        .await
    {
        Ok(c) => c,
        Err(e) => {
            tracing::error!(source, cause = %e, "source dashboard: the check was not written");
            return refuse(
                StatusCode::SERVICE_UNAVAILABLE,
                crate::refusal::catalog_code(&e),
            );
        }
    };
    let entry = AuditEntry {
        action: MANAGE,
        resource: resource(&source),
        change: Change::Changed,
    };
    if let Err(e) = caller.audit(entry).await {
        tracing::error!("source dashboard: audit: {e}");
        return refuse(StatusCode::SERVICE_UNAVAILABLE, "audit_unavailable");
    }
    tracing::info!(
        source,
        shown = body.shown,
        "a source's quality dashboard changed"
    );
    Json(SourceDashboardSaved { commit }).into_response()
}

/// What the internal route reads.
#[derive(Clone)]
pub struct Internal {
    pub pool: PgPool,
    pub documents: Arc<dyn SourceDocuments>,
    pub catalog: Arc<dyn Catalog>,
    pub tokens: Arc<dyn MachineTokens>,
}

impl std::fmt::Debug for Internal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Internal").finish_non_exhaustive()
    }
}

/// The document, read now: every source's check and the mappings on
/// `main`.
pub async fn read(
    pool: &PgPool,
    documents: &dyn SourceDocuments,
    catalog: &dyn Catalog,
) -> Result<Document, String> {
    let names: Vec<String> = sqlx::query_scalar("SELECT name FROM quality.sources ORDER BY name")
        .fetch_all(pool)
        .await
        .map_err(|e| e.to_string())?;
    let mut on = BTreeSet::new();
    for name in names {
        if sd::shown(documents.read(&name).await?.as_deref()) {
            on.insert(name);
        }
    }
    let mut mapped = BTreeMap::new();
    if !on.is_empty() {
        for m in catalog.mappings().await? {
            let Ok(parsed) = crate::mapping::Mapping::parse(&m.yaml) else {
                continue;
            };
            if let Some(from) = &parsed.from {
                mapped.insert(m.dataset.clone(), from.value.source.clone());
            }
        }
    }
    Ok(sd::document(&on, &mapped))
}

/// `GET /internal/quality/v1/source-dashboards`.
pub fn internal_routes(api: Internal) -> Router {
    Router::new()
        .route(PATH, get(internal_view))
        .with_state(api)
}

async fn internal_view(State(api): State<Internal>, headers: HeaderMap) -> Response {
    let token = headers
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    if token.and_then(|t| api.tokens.client(t)).is_none() {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "unauthorized" })),
        )
            .into_response();
    }
    match read(&api.pool, api.documents.as_ref(), api.catalog.as_ref()).await {
        Ok(d) => Json(d).into_response(),
        Err(e) => {
            tracing::error!("source dashboards: {e}");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({ "error": "unavailable" })),
            )
                .into_response()
        }
    }
}

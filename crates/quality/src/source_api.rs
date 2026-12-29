//! Sources for people (decision 0036), in the module's `user_router`: the
//! driver catalog for the form, the sources without their secrets,
//! and creating or editing one. What a caller may do is asked of its
//! [`Caller`] (`quality:ViewSources`, `quality:ManageSources` on
//! `source/<name>`), and every change is audited through it, secrets as
//! changed. A request's body may carry secrets: it is never logged. A
//! source a mapping on the catalog's `main` reads is not deleted.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, put};
use axum::{Extension, Json, Router};
use contracts::{AuditEntry, Caller, Change};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgPool;
use utoipa::{OpenApi, ToSchema};

use crate::catalog::{Catalog, DatasetMapping};
use crate::files_api::LakeFiles;
use crate::files_source_delete::{Forgotten, LakeRemoval};
use crate::mapping::Mapping;
use crate::source::{Driver, Engine, FieldKind, Source, SourceError, DRIVERS};
use crate::source_store::{self, DeclaredView, Put, Sealer, SourceView, StoreError};
use crate::tables_api;

pub const VIEW: &str = "quality:ViewSources";
pub const MANAGE: &str = "quality:ManageSources";

#[derive(Clone)]
struct SourceApi {
    pool: PgPool,
    sealer: Arc<dyn Sealer>,
    catalog: Option<Arc<dyn Catalog>>,
    /// A files source's objects, removed when it is deleted.
    lake: Option<Arc<dyn LakeFiles>>,
    /// A files source's claim on a data bucket, made when it is saved and
    /// released when it is deleted (never its bucket's files).
    locations: Option<Arc<dyn crate::files_location::Locations>>,
}

/// `GET /quality/drivers`, `GET /quality/sources`,
/// `PUT` and `DELETE /quality/sources/{name}`.
pub fn routes(pool: PgPool, sealer: Arc<dyn Sealer>, catalog: Option<Arc<dyn Catalog>>) -> Router {
    routes_with_lake(pool, sealer, catalog, None)
}

/// [`routes`], a deleted files source's lake objects removed through
/// `lake`.
pub fn routes_with_lake(
    pool: PgPool,
    sealer: Arc<dyn Sealer>,
    catalog: Option<Arc<dyn Catalog>>,
    lake: Option<Arc<dyn LakeFiles>>,
) -> Router {
    routes_full(pool, sealer, catalog, (lake, None))
}

/// [`routes_with_lake`], a files source's data bucket claimed when saved
/// and released when deleted.
pub fn routes_full(
    pool: PgPool,
    sealer: Arc<dyn Sealer>,
    catalog: Option<Arc<dyn Catalog>>,
    (lake, locations): crate::files_api::Stores,
) -> Router {
    Router::new()
        .route("/quality/drivers", get(drivers))
        .route("/quality/sources", get(list))
        .route("/quality/declared-sources", get(declared))
        .route(
            "/quality/sources/{name}",
            put(put_source).delete(delete_source),
        )
        .with_state(SourceApi {
            pool,
            sealer,
            catalog,
            lake,
            locations,
        })
}

/// The routes' OpenAPI paths and schemas, for the installation's document.
#[derive(Debug, OpenApi)]
#[openapi(
    paths(drivers, list, declared, put_source, delete_source),
    components(schemas(DriverOut, EngineOut, DriverFieldOut, FieldKindOut, SourceView,
        DeclaredView, SourceBody, Refusal, Refusals, ServerTaken, InUse, DeleteSource, FilesSourceDeleted,
        Forgotten, LakeRemoval)),
    tags((name = "sources", description = "The sources and the driver catalog")),
)]
pub struct SourceDoc;

fn resource(name: &str) -> String {
    format!("source/{name}")
}

fn forbidden() -> Response {
    (StatusCode::FORBIDDEN, Json(json!({ "error": "forbidden" }))).into_response()
}

fn internal(what: &str) -> Response {
    tracing::error!("sources: {what}");
    StatusCode::INTERNAL_SERVER_ERROR.into_response()
}

/// A driver of the catalog, for its form.
#[derive(Debug, Serialize, ToSchema)]
pub struct DriverOut {
    pub id: &'static str,
    pub engine: EngineOut,
    pub default_port: Option<u16>,
    pub fields: Vec<DriverFieldOut>,
}

/// The engine that reads a driver's sources.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum EngineOut {
    Trino,
}

/// One field of a driver's form; a `secret` one is never sent back.
#[derive(Debug, Serialize, ToSchema)]
pub struct DriverFieldOut {
    pub key: &'static str,
    pub kind: FieldKindOut,
    pub required: bool,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum FieldKindOut {
    Text,
    Port,
    Flag,
    Secret,
    /// A PEM certificate: several lines.
    Pem,
}

fn driver_out(d: &Driver) -> DriverOut {
    let engine = match d.engine {
        Engine::Trino => EngineOut::Trino,
    };
    let fields = d
        .fields
        .iter()
        .map(|f| DriverFieldOut {
            key: f.key,
            kind: match f.kind {
                FieldKind::Text => FieldKindOut::Text,
                FieldKind::Port => FieldKindOut::Port,
                FieldKind::Flag => FieldKindOut::Flag,
                FieldKind::Secret => FieldKindOut::Secret,
                FieldKind::Pem => FieldKindOut::Pem,
            },
            required: f.required,
        })
        .collect();
    DriverOut {
        id: d.id,
        engine,
        default_port: d.default_port,
        fields,
    }
}

/// The catalog, for the form of each driver.
#[utoipa::path(
    get,
    path = "/quality/drivers",
    operation_id = "quality_drivers",
    responses(
        (status = 200, description = "The driver catalog", body = Vec<DriverOut>),
        (status = 401, description = "No valid session"),
        (status = 403, description = "May neither view nor manage any source"),
    ),
    tag = "sources",
)]
async fn drivers(Extension(caller): Extension<Caller>) -> Response {
    if !caller.can_some(VIEW) && !caller.can_some(MANAGE) {
        return forbidden();
    }
    let drivers: Vec<_> = DRIVERS.iter().map(driver_out).collect();
    Json(drivers).into_response()
}

/// The sources the caller may see, without their secrets.
#[utoipa::path(
    get,
    path = "/quality/sources",
    operation_id = "quality_list_sources",
    responses(
        (status = 200, description = "The sources the caller may view, secrets by name only",
            body = Vec<SourceView>),
        (status = 401, description = "No valid session"),
        (status = 403, description = "May view no source"),
    ),
    tag = "sources",
)]
async fn list(State(api): State<SourceApi>, Extension(caller): Extension<Caller>) -> Response {
    if !caller.can_some(VIEW) {
        return forbidden();
    }
    match source_store::list(&api.pool, api.sealer.as_ref()).await {
        Ok(sources) => {
            let seen: Vec<SourceView> = sources
                .into_iter()
                .filter(|s| caller.can(VIEW, &resource(&s.name)))
                .map(|mut s| {
                    // Another source's name only to whoever may view it.
                    s.same_engine_as
                        .retain(|other| caller.can(VIEW, &resource(other)));
                    s
                })
                .collect();
            Json(seen).into_response()
        }
        Err(e) => internal(&format!("{e:?}")),
    }
}

/// The sources the configuration release declares and no one has saved,
/// for whoever may manage them: the form prefilled, the secrets to write.
#[utoipa::path(
    get,
    path = "/quality/declared-sources",
    operation_id = "quality_declared_sources",
    responses(
        (status = 200, description = "The declared sources not saved yet", body = Vec<DeclaredView>),
        (status = 401, description = "No valid session"),
        (status = 403, description = "May manage no source"),
    ),
    tag = "sources",
)]
async fn declared(State(api): State<SourceApi>, Extension(caller): Extension<Caller>) -> Response {
    if !caller.can_some(MANAGE) {
        return forbidden();
    }
    match source_store::declared(&api.pool).await {
        Ok(found) => {
            let seen: Vec<DeclaredView> = found
                .into_iter()
                .filter(|d| caller.can(MANAGE, &resource(&d.name)))
                .collect();
            Json(seen).into_response()
        }
        Err(e) => internal(&format!("{e:?}")),
    }
}

/// A source as the form sends it: secrets left out keep their value.
#[derive(Debug, Deserialize, ToSchema)]
pub struct SourceBody {
    pub driver: String,
    #[serde(default)]
    pub fields: BTreeMap<String, String>,
    #[serde(default)]
    pub secrets: BTreeMap<String, String>,
}

/// One reason a source is refused: a code the UI's texts translate, and the
/// field it is about.
#[derive(Debug, Serialize, ToSchema)]
pub struct Refusal {
    /// `name`, `unknown_driver`, `unknown_field`, `wrong_place`, `missing`,
    /// `port` or `value`.
    pub code: &'static str,
    pub field: Option<String>,
}

/// A source refused because another one already names its server
/// (decision 0108: a source is a server; its other databases are read
/// through it).
#[derive(Debug, Serialize, ToSchema)]
pub struct ServerTaken {
    /// `source_host_taken`.
    pub error: &'static str,
    /// The source that names the server.
    pub source: String,
    /// The server, `host:port` (IPv6 in brackets).
    pub server: String,
}

/// Every reason a source is refused.
#[derive(Debug, Serialize, ToSchema)]
pub struct Refusals {
    pub errors: Vec<Refusal>,
}

fn refusal(e: SourceError) -> Refusal {
    let (code, field) = match e {
        SourceError::Name => ("name", None),
        SourceError::UnknownDriver => ("unknown_driver", None),
        SourceError::UnknownField(f) => ("unknown_field", Some(f)),
        SourceError::WrongPlace(f) => ("wrong_place", Some(f)),
        SourceError::Missing(f) => ("missing", Some(f)),
        SourceError::Port(f) => ("port", Some(f)),
        SourceError::Value(f) => ("value", Some(f)),
    };
    Refusal { code, field }
}

/// Creates or edits the source `name`, and audits what it did.
#[utoipa::path(
    put,
    path = "/quality/sources/{name}",
    operation_id = "quality_put_source",
    params(("name" = String, Path, description = "The source's name")),
    request_body = SourceBody,
    responses(
        (status = 201, description = "Created; its tables are listed"),
        (status = 204, description = "Edited: fields replaced whole, secrets left out kept; its tables listed again"),
        (status = 401, description = "No valid session"),
        (status = 403, description = "May not manage this source"),
        (status = 409, description = "`source_deleting`: a deleted files source of that name still has lake objects being removed; `source_host_taken`: another source already names this server (same driver, host and port), its databases are added from that source",
            body = ServerTaken),
        (status = 422, description = "The source does not hold together: every reason",
            body = Refusals),
    ),
    tag = "sources",
)]
async fn put_source(
    State(api): State<SourceApi>,
    Extension(caller): Extension<Caller>,
    Path(name): Path<String>,
    Json(body): Json<SourceBody>,
) -> Response {
    let resource = resource(&name);
    if !caller.can(MANAGE, &resource) {
        return forbidden();
    }
    // A deleted files source's lake objects still being removed: a
    // same-named source would lose its own (it starts empty).
    match crate::files_source_delete::pending(&api.pool, &name).await {
        Ok(None) => {}
        Ok(Some(_)) => {
            return (
                StatusCode::CONFLICT,
                Json(json!({ "error": "source_deleting" })),
            )
                .into_response()
        }
        Err(e) => return internal(&e.to_string()),
    }
    let source = Source {
        name: name.clone(),
        driver: body.driver.clone(),
        fields: body.fields,
        secrets: body.secrets,
    };
    let change = match source_store::put(&api.pool, api.sealer.as_ref(), &source).await {
        Ok(Put::Created) => Change::Created,
        Ok(Put::Changed) => Change::Changed,
        Ok(Put::SecretsChanged) => Change::SecretsChanged,
        Err(StoreError::Invalid(errors)) => {
            let errors = errors.into_iter().map(refusal).collect();
            return (StatusCode::UNPROCESSABLE_ENTITY, Json(Refusals { errors })).into_response();
        }
        Err(StoreError::NotFound) => return StatusCode::NOT_FOUND.into_response(),
        Err(StoreError::ServerTaken { source, server }) => {
            return (
                StatusCode::CONFLICT,
                Json(ServerTaken {
                    error: "source_host_taken",
                    source,
                    server,
                }),
            )
                .into_response()
        }
        Err(StoreError::Seal) => return internal("sealing"),
        Err(StoreError::Db(e)) => return internal(&e.to_string()),
    };
    // Whoever saved it sees its tables a moment later (decision 0042).
    // And the other databases of its server its datasets read (0108).
    let mapped = match &api.catalog {
        Some(catalog) => catalog
            .mappings()
            .await
            .map(|m| mapped_databases(&m, &name))
            .unwrap_or_default(),
        None => Vec::new(),
    };
    tables_api::list_after_save(&api.pool, &name, &body.driver, &mapped).await;
    if source.driver == crate::source::FILES.id {
        claim_after_save(&api, &name).await;
        // The layouts an applied release declared for it (decision 0114).
        for (resource, replaced) in
            crate::files_layouts_declared::apply_logged(&api.pool, Some(&name)).await
        {
            let change = if replaced {
                Change::Changed
            } else {
                Change::Created
            };
            if let Err(e) = caller
                .audit(AuditEntry {
                    action: MANAGE,
                    resource,
                    change,
                })
                .await
            {
                tracing::warn!(source = name, "a release's layout: the audit failed: {e}");
            }
        }
    }
    let entry = AuditEntry {
        action: MANAGE,
        resource,
        change,
    };
    match caller.audit(entry).await {
        Ok(()) if change == Change::Created => StatusCode::CREATED.into_response(),
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => internal(&format!("audit: {e}")),
    }
}

/// A files source over a data bucket claims it (a bucket not marked yet:
/// the source waits for it, claimed when it is read); any other location
/// releases an earlier claim.
async fn claim_after_save(api: &SourceApi, name: &str) {
    let Some(l) = &api.locations else {
        return;
    };
    let location = crate::files_location::location_of(&api.pool, name)
        .await
        .unwrap_or(quality_files::location::Location::Landing);
    match &location {
        quality_files::location::Location::Lake { bucket, prefix } => {
            if let Err(f) = crate::files_location::claim(l.as_ref(), name, bucket, prefix).await {
                tracing::info!(
                    source = name,
                    bucket,
                    error = f.code(),
                    "a files source waits for its data bucket"
                );
            }
        }
        _ => {
            if let Err(e) = l.release(name).await {
                tracing::warn!(source = name, "a files source's claim not released: {e}");
            }
        }
    }
}

/// The datasets whose mapping on the catalog's `main` reads the source.
#[derive(Debug, Serialize, ToSchema)]
pub struct InUse {
    pub datasets: Vec<String>,
}

/// The datasets whose mapping reads `source` (`from.source`). A mapping
/// that does not parse cannot say: an error, so nothing is deleted blindly.
/// The databases of `source`'s server its datasets' mappings name by full
/// name (decision 0108), once each.
fn mapped_databases(mappings: &[DatasetMapping], source: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for m in mappings {
        let Some(from) = Mapping::parse(&m.yaml).ok().and_then(|p| p.from) else {
            continue;
        };
        if from.value.source != source {
            continue;
        }
        if let Some(db) = from.value.database() {
            if !out.iter().any(|d| d.eq_ignore_ascii_case(db)) {
                out.push(db.to_string());
            }
        }
    }
    out
}

fn reading(mappings: &[DatasetMapping], source: &str) -> Result<Vec<String>, String> {
    let mut datasets = Vec::new();
    for m in mappings {
        let parsed = Mapping::parse(&m.yaml).map_err(|_| format!("mapping {}", m.dataset))?;
        if parsed.from.is_some_and(|f| f.value.source == source) {
            datasets.push(m.dataset.clone());
        }
    }
    Ok(datasets)
}

/// A files source's name typed again, to delete it (and its files).
#[derive(Debug, Default, Deserialize, ToSchema)]
pub struct DeleteSource {
    #[serde(default)]
    pub confirm: String,
}

/// A files source deleted: what went here, and its lake objects.
#[derive(Debug, Serialize, ToSchema)]
pub struct FilesSourceDeleted {
    pub forgotten: Option<Forgotten>,
    pub lake: LakeRemoval,
}

/// Deletes the source `name`, unless a dataset's mapping reads it, and
/// audits it. A files source (decision 0114, ruling of 2026-12-21) asks
/// its name typed again (`confirm`) and takes its landed files, layouts,
/// conversions and lake objects along; asked again while its lake objects
/// are still being removed, it tries once more and says how it stands.
#[utoipa::path(
    delete,
    path = "/quality/sources/{name}",
    operation_id = "quality_delete_source",
    params(("name" = String, Path, description = "The source's name")),
    request_body(content = Option<DeleteSource>, description = "A files source's name typed again"),
    responses(
        (status = 200, description = "A files source deleted (or its earlier deletion tried again): its lake objects `done` or `pending`", body = FilesSourceDeleted),
        (status = 204, description = "Deleted, both versions of its secrets with it"),
        (status = 401, description = "No valid session"),
        (status = 403, description = "May not manage this source"),
        (status = 404, description = "No source by that name"),
        (status = 409, description = "Datasets' mappings on the catalog's main read it",
            body = InUse),
        (status = 422, description = "`confirm`: a files source's name not typed again"),
        (status = 503, description = "No catalog to ask which mappings read it"),
    ),
    tag = "sources",
)]
async fn delete_source(
    State(api): State<SourceApi>,
    Extension(caller): Extension<Caller>,
    Path(name): Path<String>,
    body: Option<Json<DeleteSource>>,
) -> Response {
    let resource = resource(&name);
    if !caller.can(MANAGE, &resource) {
        return forbidden();
    }
    let confirm = body.map(|Json(b)| b.confirm).unwrap_or_default();
    // Held until it is deleted: no draft that reads it is approved meanwhile.
    let held = match source_store::hold(&api.pool, &name, true).await {
        Ok(Some(held)) => held,
        Ok(None) => return deleted_before(&api, &name).await,
        Err(e) => return internal(&e.to_string()),
    };
    let files = match crate::files_api::is_files_source(&api.pool, &name).await {
        Ok(f) => f,
        Err(e) => return internal(&e.to_string()),
    };
    if files && confirm != name {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({ "error": "confirm" })),
        )
            .into_response();
    }
    let Some(catalog) = &api.catalog else {
        return crate::refusal::no_catalog();
    };
    let mappings = match catalog.mappings().await {
        Ok(m) => m,
        Err(e) => {
            tracing::error!("sources: catalog: {e}");
            return crate::refusal::catalog_failed(&e);
        }
    };
    match reading(&mappings, &name) {
        Ok(datasets) if datasets.is_empty() => {}
        Ok(datasets) => return (StatusCode::CONFLICT, Json(InUse { datasets })).into_response(),
        Err(e) => return internal(&e),
    }
    // Its databases' catalogs, taken before the deletion takes them along.
    let keys = match crate::source_catalog::keys(&api.pool, &name).await {
        Ok(keys) => keys,
        Err(e) => return internal(&e.to_string()),
    };
    let mut held = held;
    let forgotten = if files {
        let by = caller.account.clone();
        match crate::files_source_delete::forget(&mut held, &name, &by).await {
            Ok(f) => Some(f),
            Err(e) => return internal(&e.to_string()),
        }
    } else {
        None
    };
    match source_store::delete_held(held, &name).await {
        Ok(true) => {}
        Ok(false) => return StatusCode::NOT_FOUND.into_response(),
        Err(e) => return internal(&e.to_string()),
    }
    // Its Trino catalogs go with it (decisions 0090, point 7.5, and 0108).
    crate::source_catalog::drop_after_delete(&api.pool, &keys).await;
    // ...so a source made again with the same properties makes them again
    // (the orchestrator forgets their `catalog` steps).
    let setups: Vec<String> = keys
        .iter()
        .map(|k| crate::setup_forgets::source_key(k))
        .collect();
    crate::setup_forgets::ask_all(&api.pool, &setups).await;
    // Its process goes from the orchestrator with its tasks' history
    // (decision 0118, amended 2026-12-26), declared without it at once.
    if let Err(e) = crate::orchestrator_forgets::ask(&api.pool, &name).await {
        tracing::warn!(
            source = name,
            "a deleted source's process not asked to go: {e}"
        );
    }
    crate::orchestrator_flows::ask_redeclare();
    // Its claim on a data bucket: released; the bucket's files stay.
    if let (true, Some(l)) = (files, &api.locations) {
        if let Err(e) = l.release(&name).await {
            tracing::warn!(
                source = name,
                "a deleted files source's claim not released: {e}"
            );
        }
    }
    let entry = AuditEntry {
        action: MANAGE,
        resource,
        change: Change::Deleted,
    };
    if let Err(e) = caller.audit(entry).await {
        return internal(&format!("audit: {e}"));
    }
    if let Some(f) = &forgotten {
        tracing::info!(source = name, files = f.files, layouts = f.layouts,
            conversions = f.conversions, datasets = ?f.datasets, "a files source deleted");
    }
    if !files {
        return StatusCode::NO_CONTENT.into_response();
    }
    match lake_once(&api, &name).await {
        Ok(Some(lake)) => Json(FilesSourceDeleted { forgotten, lake }).into_response(),
        Ok(None) => StatusCode::NO_CONTENT.into_response(),
        Err(r) => *r,
    }
}

/// A name with no source: its files source's deletion tried again when one
/// is pending, else not found.
async fn deleted_before(api: &SourceApi, name: &str) -> Response {
    match lake_once(api, name).await {
        Ok(Some(lake)) => Json(FilesSourceDeleted {
            forgotten: None,
            lake,
        })
        .into_response(),
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(r) => *r,
    }
}

/// One attempt at a pending deletion's lake objects, if one is pending.
async fn lake_once(api: &SourceApi, name: &str) -> Result<Option<LakeRemoval>, Box<Response>> {
    let pending = crate::files_source_delete::pending(&api.pool, name)
        .await
        .map_err(|e| Box::new(internal(&e.to_string())))?;
    let Some(p) = pending else {
        return Ok(None);
    };
    let Some(lake) = &api.lake else {
        return Ok(Some(LakeRemoval {
            source: name.to_string(),
            lake: "pending".into(),
            objects_removed: p.objects_removed,
            error: Some("the lake: not configured".into()),
        }));
    };
    crate::files_source_delete::empty_lake(&api.pool, lake.as_ref(), &p)
        .await
        .map(Some)
        .map_err(|e| Box::new(internal(&e.to_string())))
}

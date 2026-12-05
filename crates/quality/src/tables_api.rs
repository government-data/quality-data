//! A source's tables for people (decision 0042), in the module's
//! `user_router`: `GET /quality/sources/{name}/tables` gives its last
//! listing and where the next one stands, behind `quality:ViewSources`;
//! `POST` queues a new one, behind `quality:ManageSources` on
//! `source/<name>`, audited. Saving a source queues one too
//! ([`list_after_save`]).

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Extension, Json, Router};
use contracts::{AuditEntry, Caller, Change};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use utoipa::{OpenApi, ToSchema};
use uuid::Uuid;

use crate::refusal::refuse;
use crate::source_api::{MANAGE, VIEW};
use crate::source_tables::{self, listable, ListingReason, ListingState, ListingView, SourceTable};

/// `GET` and `POST /quality/sources/{name}/tables`, and
/// `GET /quality/sources/{name}/databases`.
pub fn routes(pool: PgPool) -> Router {
    Router::new()
        .route("/quality/sources/{name}/tables", get(listing).post(refresh))
        .route("/quality/sources/{name}/databases", get(databases))
        .with_state(pool)
}

/// Which database of the source's server (decision 0108); none for its own.
#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct InDatabase {
    /// A database of the source's server other than its own.
    pub database: Option<String>,
}

/// A database of a source's server, as the explorer shows it.
#[derive(Debug, Serialize, ToSchema)]
pub struct DatabaseView {
    pub name: String,
    /// The source's own database (its `database` field).
    pub own: bool,
    /// Opened or mapped: it has a catalog and a listing of its own.
    pub opened: bool,
}

/// The routes' OpenAPI paths and schemas.
#[derive(Debug, OpenApi)]
#[openapi(
    paths(listing, refresh, databases),
    components(schemas(
        ListingView,
        ListingState,
        ListingReason,
        SourceTable,
        ListingQueued,
        DatabaseView
    )),
    tags((name = "sources", description = "The sources and the driver catalog")),
)]
pub struct TablesDoc;

/// The listing job queued.
#[derive(Debug, Serialize, ToSchema)]
pub struct ListingQueued {
    #[schema(value_type = String)]
    pub job: Uuid,
}

fn internal(e: &sqlx::Error) -> Response {
    tracing::error!("source tables: {e}");
    StatusCode::INTERNAL_SERVER_ERROR.into_response()
}

async fn driver_of(pool: &PgPool, name: &str) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT driver FROM quality.sources WHERE name = $1")
        .bind(name)
        .fetch_optional(pool)
        .await
}

/// The source's last listing, and whether a newer one is coming.
#[utoipa::path(
    get,
    path = "/quality/sources/{name}/tables",
    operation_id = "quality_source_tables",
    params(("name" = String, Path, description = "The source's name"), InDatabase),
    responses(
        (status = 200, description = "Its last listing, names only", body = ListingView),
        (status = 401, description = "No valid session"),
        (status = 403, description = "May not view this source"),
        (status = 404, description = "No such source"),
    ),
    tag = "sources",
)]
async fn listing(
    State(pool): State<PgPool>,
    Extension(caller): Extension<Caller>,
    Path(name): Path<String>,
    Query(at): Query<InDatabase>,
) -> Response {
    if !caller.can(VIEW, &format!("source/{name}")) {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    match driver_of(&pool, &name).await {
        Ok(Some(_)) => {}
        Ok(None) => return refuse(StatusCode::NOT_FOUND, "no_such_source"),
        Err(e) => return internal(&e),
    }
    // Another database's listing is its catalog's; never opened, none yet.
    let key = match crate::source_catalog::key_of(&pool, &name, at.database.as_deref(), false).await
    {
        Ok(key) => key,
        Err(e) => return internal(&e),
    };
    let Some(key) = key else {
        return Json(source_tables::assemble(None, None)).into_response();
    };
    match source_tables::view(&pool, &key).await {
        Ok(view) => Json(view).into_response(),
        Err(e) => internal(&e),
    }
}

/// The databases of the source's server: its own, those its login may
/// read as its last listing found them, and those opened or mapped.
#[utoipa::path(
    get,
    path = "/quality/sources/{name}/databases",
    operation_id = "quality_source_databases",
    params(("name" = String, Path, description = "The source's name")),
    responses(
        (status = 200, description = "Its server's databases, by name", body = Vec<DatabaseView>),
        (status = 401, description = "No valid session"),
        (status = 403, description = "May not view this source"),
        (status = 404, description = "No such source"),
    ),
    tag = "sources",
)]
async fn databases(
    State(pool): State<PgPool>,
    Extension(caller): Extension<Caller>,
    Path(name): Path<String>,
) -> Response {
    if !caller.can(VIEW, &format!("source/{name}")) {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    match driver_of(&pool, &name).await {
        Ok(Some(_)) => {}
        Ok(None) => return refuse(StatusCode::NOT_FOUND, "no_such_source"),
        Err(e) => return internal(&e),
    }
    let found = async {
        let own = crate::source_store::database_of(&pool, &name).await?;
        let listed = source_tables::databases(&pool, &name).await?;
        let opened: Vec<String> = sqlx::query_scalar(
            "SELECT database FROM quality.source_catalogs WHERE source = $1 ORDER BY database",
        )
        .bind(&name)
        .fetch_all(&pool)
        .await?;
        Ok::<_, sqlx::Error>(database_views(own.as_deref(), &listed, &opened))
    };
    match found.await {
        Ok(views) => Json(views).into_response(),
        Err(e) => internal(&e),
    }
}

/// The server's databases once each, the source's own first, then by name.
pub fn database_views(
    own: Option<&str>,
    listed: &[String],
    opened: &[String],
) -> Vec<DatabaseView> {
    let same = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
    let mut out: Vec<DatabaseView> = Vec::new();
    for name in own
        .into_iter()
        .chain(listed.iter().map(String::as_str))
        .chain(opened.iter().map(String::as_str))
    {
        if out.iter().any(|d| same(&d.name, name)) {
            continue;
        }
        let is_own = own.is_some_and(|o| same(o, name));
        out.push(DatabaseView {
            name: name.to_string(),
            own: is_own,
            opened: is_own || opened.iter().any(|o| same(o, name)),
        });
    }
    out[usize::from(own.is_some())..].sort_by_key(|d| d.name.to_lowercase());
    out
}

/// Lists the source's tables again.
#[utoipa::path(
    post,
    path = "/quality/sources/{name}/tables",
    operation_id = "quality_list_source_tables",
    params(("name" = String, Path, description = "The source's name"), InDatabase),
    responses(
        (status = 202, description = "The listing job queued", body = ListingQueued),
        (status = 401, description = "No valid session"),
        (status = 403, description = "May not manage this source"),
        (status = 404, description = "No such source"),
        (status = 422, description = "Its driver is read by no engine here (`engine`)"),
    ),
    tag = "sources",
)]
async fn refresh(
    State(pool): State<PgPool>,
    Extension(caller): Extension<Caller>,
    Path(name): Path<String>,
    Query(at): Query<InDatabase>,
) -> Response {
    let resource = format!("source/{name}");
    if !caller.can(MANAGE, &resource) {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    match driver_of(&pool, &name).await {
        Ok(Some(d)) if listable(&d) => {}
        Ok(Some(_)) => return refuse(StatusCode::UNPROCESSABLE_ENTITY, "engine"),
        Ok(None) => return refuse(StatusCode::NOT_FOUND, "no_such_source"),
        Err(e) => return internal(&e),
    }
    // Opening another database of its server makes its catalog (0108).
    let key = match crate::source_catalog::key_of(&pool, &name, at.database.as_deref(), true).await
    {
        Ok(Some(key)) => key,
        Ok(None) => return refuse(StatusCode::NOT_FOUND, "no_such_source"),
        Err(e) => return internal(&e),
    };
    let job = match queue(&pool, &key).await {
        Ok(job) => job,
        Err(e) => return internal(&e),
    };
    let entry = AuditEntry {
        action: MANAGE,
        resource,
        change: Change::Ran,
    };
    if let Err(e) = caller.audit(entry).await {
        tracing::error!("source tables: audit: {e}");
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    (StatusCode::ACCEPTED, Json(ListingQueued { job })).into_response()
}

async fn queue(pool: &PgPool, name: &str) -> Result<Uuid, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let job = source_tables::queue(&mut tx, name).await?;
    tx.commit().await?;
    Ok(job)
}

/// Queues the listing of a source just saved, if an engine reads it: its
/// own database, and every other database of its server its datasets'
/// mappings name (decision 0108), so their catalogs are made before a cut
/// reads them. The source is saved either way: a listing that could not be
/// queued is logged, and can be asked again.
pub(crate) async fn list_after_save(pool: &PgPool, name: &str, driver: &str, mapped: &[String]) {
    if !listable(driver) {
        return;
    }
    let queued = async {
        queue(pool, name).await?;
        for db in mapped {
            if let Some(key) = crate::source_catalog::key_of(pool, name, Some(db), true).await? {
                if key != name {
                    queue(pool, &key).await?;
                }
            }
        }
        Ok::<_, sqlx::Error>(())
    };
    if let Err(e) = queued.await {
        tracing::warn!(source = name, "listing after saving: {e}");
    }
}

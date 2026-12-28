//! Asking for a map of a source's table (decisions 0038 and 0053), in the
//! module's `user_router`: `POST /quality/sources/{name}/maps` queues a
//! `map` job for one table and the dataset it becomes, a name `main` does
//! not have; its report publishes the dataset and opens its first cut.
//! `GET /quality/maps/{job}` says how far it went. Behind
//! `quality:ManageDatasets` on `dataset/<dataset>`, asked of the request's
//! [`Caller`], and the map audited.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use contracts::{AuditEntry, Caller, Change};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgPool;
use utoipa::{OpenApi, ToSchema};
use uuid::Uuid;

use crate::catalog::Catalog;
use crate::dataset_api::{recent_cuts, CutOut};
use crate::firing::queue_job;
use crate::mapping::ReadFrom;
use crate::proposal::Patterns;
use crate::refusal::refuse;
use crate::source::valid_name;
use crate::source_store;

pub const MANAGE: &str = "quality:ManageDatasets";
/// The largest sample a map may ask for.
const MAX_SAMPLE: u64 = 1_000_000;

#[derive(Clone)]
struct MapApi {
    pool: PgPool,
    patterns: Patterns,
    catalog: Option<Arc<dyn Catalog>>,
}

/// `POST /quality/sources/{name}/maps` and `GET /quality/maps/{job}`; each
/// job queued carries `patterns`, the installation's, so its profile and
/// its proposal use the same.
pub fn routes(pool: PgPool, patterns: Patterns, catalog: Option<Arc<dyn Catalog>>) -> Router {
    Router::new()
        .route("/quality/sources/{name}/maps", post(ask))
        .route("/quality/maps/{job}", get(progress))
        .with_state(MapApi {
            pool,
            patterns,
            catalog,
        })
}

/// The route's OpenAPI path and schemas.
#[derive(Debug, OpenApi)]
#[openapi(
    paths(ask, progress),
    components(schemas(MapBody, MapOut, MapProgress)),
    tags((name = "maps", description = "Proposing a dataset from a source's table")),
)]
pub struct MapDoc;

/// Which table to map, and the dataset it becomes.
#[derive(Debug, Deserialize, ToSchema)]
pub struct MapBody {
    /// `table` or `schema.table`, as the source names it.
    pub table: String,
    /// The dataset's name: `a-z`, `0-9`, `_`, starting with a letter.
    pub dataset: String,
    /// Rows to profile; 10,000 when left out.
    pub sample: Option<u64>,
}

/// The map job queued, and the dataset it makes.
#[derive(Debug, Serialize, ToSchema)]
pub struct MapOut {
    #[schema(value_type = String)]
    pub job: Uuid,
    pub dataset: String,
}

/// How far a map went: its job, then the dataset's first cut.
#[derive(Debug, Serialize, ToSchema)]
pub struct MapProgress {
    pub dataset: String,
    /// The map job's state: `queued`, `running`, `done` or `failed`.
    pub state: String,
    /// Why the job failed: the reason's code (`table_not_listed`, the
    /// engine's class…; `engine` when nothing more is known).
    pub error: Option<String>,
    /// The engine's words on the failed statement, when a run reported any
    /// (one line; it may quote a value, as the cuts' dialog shows it).
    pub detail: Option<String>,
    /// The sample is profiled and waits for the form (decision 0111): the
    /// person publishes it with `POST /quality/maps/{job}/publish`.
    pub sampled: bool,
    /// Once published, the dataset's latest cut.
    pub cut: Option<CutOut>,
}

/// Queues the map of a source's table.
#[utoipa::path(
    post,
    path = "/quality/sources/{name}/maps",
    operation_id = "quality_map_table",
    params(("name" = String, Path, description = "The source's name")),
    request_body = MapBody,
    responses(
        (status = 201, description = "The map job queued", body = MapOut),
        (status = 401, description = "No valid session"),
        (status = 403, description = "May not manage this dataset"),
        (status = 404, description = "No such source"),
        (status = 409, description = "`dataset_exists`: the catalog has that dataset"),
        (status = 422, description = "`dataset`, `table` or `sample` does not hold"),
        (status = 503, description = "No catalog to know the dataset"),
    ),
    tag = "maps",
)]
async fn ask(
    State(MapApi {
        pool,
        patterns,
        catalog,
    }): State<MapApi>,
    Extension(caller): Extension<Caller>,
    Path(name): Path<String>,
    Json(body): Json<MapBody>,
) -> Response {
    let resource = format!("dataset/{}", body.dataset);
    if !caller.can(MANAGE, &resource) {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    if !valid_name(&body.dataset) {
        return refuse(StatusCode::UNPROCESSABLE_ENTITY, "dataset");
    }
    let from = ReadFrom {
        source: name.clone(),
        table: body.table.clone(),
        window: None,
        load: None,
    };
    if !from.is_valid() {
        return refuse(StatusCode::UNPROCESSABLE_ENTITY, "table");
    }
    let sample = body.sample.unwrap_or(10_000);
    if sample == 0 || sample > MAX_SAMPLE {
        return refuse(StatusCode::UNPROCESSABLE_ENTITY, "sample");
    }
    match source_store::exists(&pool, &name).await {
        Ok(true) => {}
        Ok(false) => return refuse(StatusCode::NOT_FOUND, "no_such_source"),
        Err(e) => {
            tracing::error!("map: {e}");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    }
    // A full name's database is read by its own catalog (decision 0108),
    // kept from now on; the map job reads it by its key.
    let key = match crate::source_catalog::key_of(&pool, &name, from.database(), true).await {
        Ok(Some(key)) => key,
        Ok(None) => return refuse(StatusCode::UNPROCESSABLE_ENTITY, "table"),
        Err(e) => {
            tracing::error!("map: {e}");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };
    // A map publishes on `main`: never over a dataset that is there.
    let Some(catalog) = catalog else {
        return crate::refusal::no_catalog();
    };
    match catalog.snapshot(&body.dataset).await {
        Ok(None) => {}
        Ok(Some(_)) => return refuse(StatusCode::CONFLICT, "dataset_exists"),
        Err(e) => {
            tracing::error!("map: catalog: {e}");
            return refuse(StatusCode::SERVICE_UNAVAILABLE, "catalog_unavailable");
        }
    }
    // The owners' directory keys, which the profile counts each column's
    // values against (decision 0112): the form proposes the owners' link
    // only for a column whose values are the directory's.
    let owner_keys = match crate::map_run::owner_keys(&pool).await {
        Ok(keys) => keys,
        Err(e) => {
            tracing::warn!("map: the owners' keys: {e}");
            Vec::new()
        }
    };
    let mut parameters = json!({
        // The catalog it reads, which the job runner takes as its source.
        "source": key,
        "table": body.table,
        "sample": sample,
        "patterns": patterns,
        "requested_by": caller.account,
    });
    if !owner_keys.is_empty() {
        parameters[crate::map_run::OWNER_KEYS] = json!(owner_keys);
    }
    let queued = async {
        let mut tx = pool.begin().await?;
        let job = queue_job(&mut tx, "map", Some(&body.dataset), &parameters).await?;
        tx.commit().await?;
        Ok::<_, sqlx::Error>(job)
    };
    let job = match queued.await {
        Ok(job) => job,
        Err(e) => {
            tracing::error!("map: {e}");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };
    let entry = AuditEntry {
        action: MANAGE,
        resource,
        change: Change::Ran,
    };
    if let Err(e) = caller.audit(entry).await {
        tracing::error!("map: audit: {e}");
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    let out = MapOut {
        job,
        dataset: body.dataset,
    };
    (StatusCode::CREATED, Json(out)).into_response()
}

/// How far the map `job` went.
#[utoipa::path(
    get,
    path = "/quality/maps/{job}",
    operation_id = "quality_map_progress",
    params(("job" = String, Path, description = "The map job")),
    responses(
        (status = 200, description = "The map and its first cut", body = MapProgress),
        (status = 401, description = "No valid session"),
        (status = 403, description = "May not manage its dataset"),
        (status = 404, description = "No such map"),
    ),
    tag = "maps",
)]
async fn progress(
    State(api): State<MapApi>,
    Extension(caller): Extension<Caller>,
    Path(job): Path<Uuid>,
) -> Response {
    let row: Result<Option<(String, String, Option<String>)>, sqlx::Error> = sqlx::query_as(
        "SELECT dataset, state, error FROM quality.jobs WHERE id = $1 AND kind = 'map'",
    )
    .bind(job)
    .fetch_optional(&api.pool)
    .await;
    let (dataset, state, error) = match row {
        Ok(Some(row)) => row,
        Ok(None) => return refuse(StatusCode::NOT_FOUND, "no_such_map"),
        Err(e) => {
            tracing::error!("map progress: {e}");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };
    if !caller.can(MANAGE, &format!("dataset/{dataset}")) {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    let cut = if state == "done" {
        match recent_cuts(&api.pool, &dataset, 1).await {
            Ok(cuts) => cuts.into_iter().next(),
            Err(e) => {
                tracing::error!("map progress: {e}");
                return StatusCode::INTERNAL_SERVER_ERROR.into_response();
            }
        }
    } else {
        None
    };
    let sampled = if state == "done" {
        match crate::map_form::sample::waiting(&api.pool, job).await {
            Ok(waiting) => waiting,
            Err(e) => {
                tracing::error!("map progress: {e}");
                return StatusCode::INTERNAL_SERVER_ERROR.into_response();
            }
        }
    } else {
        false
    };
    let (error, detail) = if state == "failed" {
        match crate::job_failure::cause(&api.pool, job).await {
            Ok(cause) => (
                crate::job_failure::shown_error(error, cause.as_ref()),
                cause.and_then(|c| c.message),
            ),
            Err(e) => {
                tracing::warn!("map progress: its cause: {e}");
                (error, None)
            }
        }
    } else {
        (None, None)
    };
    let out = MapProgress {
        sampled,
        dataset,
        error,
        detail,
        state,
        cut,
    };
    Json(out).into_response()
}

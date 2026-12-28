//! The maps of a source's tables still open (decision 0111): queued or
//! profiling, profiled with a proposal nobody published yet, or failed.
//! The explorer marks each table by them, so a proposal waiting for
//! review is not lost when its toast is closed or the page reloaded.
//!
//! - `GET /quality/sources/{name}/maps`: the newest map of each table of
//!   the source that is still open, behind `quality:ViewSources`.
//! - `POST /quality/maps/{job}/discard`: puts aside a proposal (its sample
//!   deleted, never published) or a failure, behind
//!   `quality:ManageDatasets` on its dataset, audited.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use chrono::{DateTime, Utc};
use contracts::{AuditEntry, Caller, Change};
use serde::Serialize;
use sqlx::PgPool;
use utoipa::{OpenApi, ToSchema};
use uuid::Uuid;

use crate::map_api::MANAGE;
use crate::refusal::refuse;
use crate::source_api::VIEW;

/// A failed map older than this is no longer shown.
const FAILED_SHOWN_DAYS: i64 = 30;

/// `GET /quality/sources/{name}/maps` and `POST /quality/maps/{job}/discard`.
pub fn routes(pool: PgPool) -> Router {
    Router::new()
        .route("/quality/sources/{name}/maps", get(open_maps))
        .route("/quality/maps/{job}/discard", post(discard))
        .with_state(pool)
}

/// The route's OpenAPI path and schemas.
#[derive(Debug, OpenApi)]
#[openapi(
    paths(open_maps, discard),
    components(schemas(OpenMap)),
    tags((name = "maps", description = "Proposing a dataset from a source's table")),
)]
pub struct MapOpenDoc;

/// A map of a source's table still open.
#[derive(Debug, Serialize, ToSchema)]
pub struct OpenMap {
    #[schema(value_type = String)]
    pub job: Uuid,
    /// The dataset it is to become.
    pub dataset: String,
    /// The table as the map named it.
    pub table: String,
    /// Another database of the source's server (decision 0108); none: its own.
    pub database: Option<String>,
    /// The table's schema (empty when the map named none) and its name.
    pub schema: String,
    pub name: String,
    /// `queued`, `mapping` (profiling), `sampled` (a proposal waits for
    /// review) or `failed`.
    pub stage: String,
    /// Why it failed: the reason's code (`engine` when nothing more is known).
    pub error: Option<String>,
    /// The engine's words on the failed statement, if a run reported any.
    pub detail: Option<String>,
    /// When it was asked for.
    #[schema(value_type = String, format = DateTime)]
    pub since: DateTime<Utc>,
    /// The caller may review, retry or discard it (`quality:ManageDatasets`).
    pub manages: bool,
}

/// A map job's row, as the listing reads it.
type Row = (
    Uuid,
    String,
    String,
    Option<String>,
    String,
    String,
    Option<String>,
    DateTime<Utc>,
    bool,
    bool,
);

/// The stage of an open map, or none when it is over (published,
/// discarded, done before samples were kept, or failed long ago).
fn stage_of(
    state: &str,
    sampled: bool,
    discarded: bool,
    at: DateTime<Utc>,
) -> Option<&'static str> {
    if discarded {
        return None;
    }
    match state {
        "queued" => Some("queued"),
        "running" => Some("mapping"),
        "done" if sampled => Some("sampled"),
        "failed" if Utc::now() - at < chrono::Duration::days(FAILED_SHOWN_DAYS) => Some("failed"),
        _ => None,
    }
}

/// `schema` and `name` of a table named `[database.]schema.table` or `table`.
fn place(table: &str) -> (String, String) {
    let parts: Vec<&str> = table.split('.').collect();
    let name = parts.last().copied().unwrap_or_default().to_string();
    let schema = if parts.len() >= 2 {
        parts[parts.len() - 2].to_string()
    } else {
        String::new()
    };
    (schema, name)
}

/// The newest map of each table of `source`, open or not, newest first.
async fn newest(pool: &PgPool, source: &str) -> Result<Vec<Row>, sqlx::Error> {
    sqlx::query_as(
        "SELECT * FROM (
           SELECT DISTINCT ON (j.parameters->>'source', lower(j.parameters->>'table'))
                  j.id, j.dataset, j.state, j.error,
                  j.parameters->>'source', j.parameters->>'table', c.database, j.created_at,
                  (s.job IS NOT NULL AND s.published_at IS NULL), d.job IS NOT NULL
             FROM quality.jobs j
             LEFT JOIN quality.source_catalogs c ON c.key = j.parameters->>'source'
             LEFT JOIN quality.map_samples s ON s.job = j.id
             LEFT JOIN quality.map_discards d ON d.job = j.id
            WHERE j.kind = 'map' AND j.dataset IS NOT NULL
              AND j.parameters->>'table' IS NOT NULL
              AND (j.parameters->>'source' = $1 OR c.source = $1)
            ORDER BY j.parameters->>'source', lower(j.parameters->>'table'), j.created_at DESC
         ) newest ORDER BY created_at DESC",
    )
    .bind(source)
    .fetch_all(pool)
    .await
}

/// The maps of the source's tables still open.
#[utoipa::path(
    get,
    path = "/quality/sources/{name}/maps",
    operation_id = "quality_open_maps",
    params(("name" = String, Path, description = "The source's name")),
    responses(
        (status = 200, description = "The newest open map of each table", body = Vec<OpenMap>),
        (status = 401, description = "No valid session"),
        (status = 403, description = "May not view this source"),
    ),
    tag = "maps",
)]
async fn open_maps(
    State(pool): State<PgPool>,
    Extension(caller): Extension<Caller>,
    Path(name): Path<String>,
) -> Response {
    if !caller.can(VIEW, &format!("source/{name}")) {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    let rows = match newest(&pool, &name).await {
        Ok(rows) => rows,
        Err(e) => {
            tracing::error!("open maps: {e}");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };
    let mut open: Vec<OpenMap> = rows
        .into_iter()
        .filter_map(
            |(job, dataset, state, error, key, table, other, since, sampled, discarded)| {
                let stage = stage_of(&state, sampled, discarded, since)?;
                let (schema, table_name) = place(&table);
                Some(OpenMap {
                    manages: caller.can(MANAGE, &format!("dataset/{dataset}")),
                    job,
                    dataset,
                    database: (key != name).then_some(other).flatten(),
                    table,
                    schema,
                    name: table_name,
                    stage: stage.to_string(),
                    error: (stage == "failed").then_some(error).flatten(),
                    detail: None,
                    since,
                })
            },
        )
        .collect();
    // A failure says its cause (the bundle refused, the engine's words).
    for m in open.iter_mut().filter(|m| m.stage == "failed") {
        match crate::job_failure::cause(&pool, m.job).await {
            Ok(cause) => {
                m.error = crate::job_failure::shown_error(m.error.take(), cause.as_ref());
                m.detail = cause.and_then(|c| c.message);
            }
            Err(e) => tracing::warn!("open maps: a failure's cause: {e}"),
        }
    }
    Json(open).into_response()
}

/// Puts aside the map `job`: its proposal or its failure.
#[utoipa::path(
    post,
    path = "/quality/maps/{job}/discard",
    operation_id = "quality_map_discard",
    params(("job" = String, Path, description = "The map job")),
    responses(
        (status = 204, description = "Discarded: no longer shown, never published"),
        (status = 401, description = "No valid session"),
        (status = 403, description = "May not manage its dataset"),
        (status = 404, description = "No such map"),
        (status = 409, description = "`not_open`: in course, published or discarded already"),
    ),
    tag = "maps",
)]
async fn discard(
    State(pool): State<PgPool>,
    Extension(caller): Extension<Caller>,
    Path(job): Path<Uuid>,
) -> Response {
    let row: Result<Option<(String, String)>, sqlx::Error> =
        sqlx::query_as("SELECT dataset, state FROM quality.jobs WHERE id = $1 AND kind = 'map'")
            .bind(job)
            .fetch_optional(&pool)
            .await;
    let (dataset, state) = match row {
        Ok(Some(row)) => row,
        Ok(None) => return refuse(StatusCode::NOT_FOUND, "no_such_map"),
        Err(e) => {
            tracing::error!("map discard: {e}");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };
    let resource = format!("dataset/{dataset}");
    if !caller.can(MANAGE, &resource) {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    match put_aside(&pool, job, &state, &caller.account).await {
        Ok(true) => {}
        Ok(false) => return refuse(StatusCode::CONFLICT, "not_open"),
        Err(e) => {
            tracing::error!("map discard: {e}");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    }
    let entry = AuditEntry {
        action: MANAGE,
        resource,
        change: Change::Deleted,
    };
    if let Err(e) = caller.audit(entry).await {
        tracing::error!("map discard: audit: {e}");
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    StatusCode::NO_CONTENT.into_response()
}

/// Records the discard of `job` in `state`; `false` when it was not open:
/// in course, its sample published (or gone), or discarded already.
async fn put_aside(pool: &PgPool, job: Uuid, state: &str, by: &str) -> Result<bool, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let open = match state {
        // Deleted unless published: the claim of a publish wins.
        "done" => {
            sqlx::query("DELETE FROM quality.map_samples WHERE job = $1 AND published_at IS NULL")
                .bind(job)
                .execute(&mut *tx)
                .await?
                .rows_affected()
                == 1
        }
        "failed" => true,
        _ => false,
    };
    if !open {
        return Ok(false);
    }
    let kept = sqlx::query(
        "INSERT INTO quality.map_discards (job, discarded_by) VALUES ($1, $2)
         ON CONFLICT (job) DO NOTHING",
    )
    .bind(job)
    .bind(by)
    .execute(&mut *tx)
    .await?
    .rows_affected()
        == 1;
    if !kept {
        return Ok(false);
    }
    tx.commit().await?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_is_placed_by_its_last_two_names() {
        assert_eq!(
            place("Db.contab.Asientos"),
            ("contab".into(), "Asientos".into())
        );
        assert_eq!(place("dbo.T"), ("dbo".into(), "T".into()));
        assert_eq!(place("T"), (String::new(), "T".into()));
    }

    #[test]
    fn only_open_maps_have_a_stage() {
        let now = Utc::now();
        assert_eq!(stage_of("queued", false, false, now), Some("queued"));
        assert_eq!(stage_of("running", false, false, now), Some("mapping"));
        assert_eq!(stage_of("done", true, false, now), Some("sampled"));
        assert_eq!(stage_of("done", false, false, now), None);
        assert_eq!(stage_of("failed", false, false, now), Some("failed"));
        assert_eq!(stage_of("failed", false, true, now), None);
        let old = now - chrono::Duration::days(FAILED_SHOWN_DAYS + 1);
        assert_eq!(stage_of("failed", false, false, old), None);
    }
}

//! The lake listed as a source (decision 0043, point 1): the warehouse's
//! namespaces as schemas and each table with its columns, from the lake's
//! Iceberg catalog and the tables' metadata, never a row. The server lists
//! it itself through its catalog port (decision 0090, ruling 126: no job,
//! no engine); the installation keeps its last listing.
//! `GET /quality/lake/tables` gives it to whoever may view some rules;
//! `POST` lists again, behind `quality:ManageSources` on some source,
//! audited.

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{extract::State, Extension, Json, Router};
use contracts::{AuditEntry, Caller, Change};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use utoipa::OpenApi;
use uuid::Uuid;

use std::sync::Arc;

use crate::lake::{self, TableCatalog};
use crate::refusal::refuse;
use crate::source_api::MANAGE;
use crate::source_tables::{assemble, Kept, ListingView, SourceColumn, SourceTable, MAX_TABLES};
use crate::tables_api::ListingQueued;

/// The job's kind.
pub const KIND: &str = "lake_tables";
/// Who may read the lake's listing: whoever may view some rules.
const VIEW_RULES: &str = "quality:ViewRules";
/// The longest namespace, table or column name a listing takes.
const MAX_NAME: usize = 255;

/// A listing of the lake.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LakeListing {
    pub tables: Vec<SourceTable>,
    /// More than [`MAX_TABLES`] were there.
    #[serde(default)]
    pub truncated: bool,
}

impl LakeListing {
    /// At most [`MAX_TABLES`], each named and its columns too.
    pub fn is_valid(&self) -> bool {
        let named = |s: &str| !s.is_empty() && s.chars().count() <= MAX_NAME;
        self.tables.len() <= MAX_TABLES
            && self.tables.iter().all(|t| {
                named(&t.schema)
                    && named(&t.name)
                    && t.columns
                        .iter()
                        .all(|c| named(&c.name) && !c.data_type.is_empty())
            })
    }
}

#[derive(Clone)]
struct Api {
    pool: PgPool,
    tables: Option<Arc<dyn TableCatalog>>,
}

/// `GET` and `POST /quality/lake/tables`; without the lake's catalog the
/// `POST` answers 503.
pub fn routes(pool: PgPool, tables: Option<Arc<dyn TableCatalog>>) -> Router {
    Router::new()
        .route("/quality/lake/tables", get(listing).post(refresh))
        .with_state(Api { pool, tables })
}

/// The routes' OpenAPI paths.
#[derive(Debug, OpenApi)]
#[openapi(paths(listing, refresh))]
pub struct LakeTablesDoc;

fn internal(e: &sqlx::Error) -> Response {
    tracing::error!("lake tables: {e}");
    StatusCode::INTERNAL_SERVER_ERROR.into_response()
}

/// The lake's last listing.
pub async fn view(pool: &PgPool) -> Result<ListingView, sqlx::Error> {
    let kept: Option<Kept> =
        sqlx::query_as("SELECT job, listed_at, tables, truncated FROM quality.lake_tables")
            .fetch_optional(pool)
            .await?;
    Ok(assemble(None, kept))
}

/// Lists the lake from `catalog`: every namespace's tables by name, at
/// most [`MAX_TABLES`], each with its columns from its metadata.
/// `buckets`: the layers buckets, listed after `qd-lake` (decision 0114,
/// layers per bucket; a dataset's schemas are in one bucket only).
pub async fn list(catalog: &dyn TableCatalog, buckets: &[String]) -> Result<LakeListing, String> {
    let mut named = Vec::new();
    let mut truncated = false;
    let warehouses = std::iter::once(lake::WAREHOUSE).chain(buckets.iter().map(String::as_str));
    'all: for warehouse in warehouses {
        let mut namespaces = catalog.namespaces(warehouse).await?;
        namespaces.sort();
        for ns in namespaces {
            let mut tables = catalog.tables(warehouse, &ns).await?;
            tables.sort();
            for t in tables {
                if named.len() == MAX_TABLES {
                    truncated = true;
                    break 'all;
                }
                named.push((warehouse, ns.clone(), t));
            }
        }
    }
    let mut tables = Vec::with_capacity(named.len());
    for (warehouse, ns, t) in named {
        // A table dropped since it was listed is left out.
        let Some(columns) = catalog.columns(warehouse, &ns, &t).await? else {
            continue;
        };
        let columns = columns
            .into_iter()
            .map(|(name, data_type)| SourceColumn {
                name,
                data_type,
                nullable: None,
            })
            .collect();
        tables.push(SourceTable {
            schema: ns,
            name: t,
            bucket: Some(warehouse.to_string()),
            columns,
        });
    }
    Ok(LakeListing { tables, truncated })
}

/// Keeps a listing the server read as the lake's last.
async fn keep(pool: &PgPool, id: Uuid, listing: &LakeListing) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO quality.lake_tables (job, asked_at, tables, truncated)
         VALUES ($1, now(), $2, $3)
         ON CONFLICT (id) DO UPDATE
            SET job = EXCLUDED.job, asked_at = EXCLUDED.asked_at, listed_at = now(),
                tables = EXCLUDED.tables, truncated = EXCLUDED.truncated",
    )
    .bind(id)
    .bind(sqlx::types::Json(&listing.tables))
    .bind(listing.truncated)
    .execute(pool)
    .await
    .map(|_| ())
}

/// The lake's last listing, names and columns only.
#[utoipa::path(get, path = "/quality/lake/tables", operation_id = "quality_lake_tables",
    tag = "sources",
    responses((status = 200, description = "Its last listing", body = ListingView),
        (status = 401), (status = 403, description = "May view no rules")))]
async fn listing(State(api): State<Api>, Extension(caller): Extension<Caller>) -> Response {
    if !caller.can_some(VIEW_RULES) {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    match view(&api.pool).await {
        Ok(view) => Json(view).into_response(),
        Err(e) => internal(&e),
    }
}

/// Lists the lake again, from its catalog; answers once it is kept.
#[utoipa::path(post, path = "/quality/lake/tables", operation_id = "quality_list_lake_tables",
    tag = "sources",
    responses((status = 202, description = "Listed and kept; `job` names the listing", body = ListingQueued),
        (status = 401), (status = 403, description = "May manage no source"),
        (status = 503, description = "No lake catalog here, or it did not answer")))]
async fn refresh(State(api): State<Api>, Extension(caller): Extension<Caller>) -> Response {
    if !caller.can_some(MANAGE) {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    let Some(catalog) = api.tables.clone() else {
        return refuse(StatusCode::SERVICE_UNAVAILABLE, "lake_not_configured");
    };
    let buckets = crate::gold_install::installed_layers(&api.pool)
        .await
        .unwrap_or_default();
    let listing = match list(catalog.as_ref(), &buckets).await {
        Ok(l) => l,
        Err(e) => {
            tracing::warn!("lake tables: listing: {e}");
            return refuse(StatusCode::SERVICE_UNAVAILABLE, "lake_unavailable");
        }
    };
    let job = Uuid::new_v4();
    if let Err(e) = keep(&api.pool, job, &listing).await {
        return internal(&e);
    }
    let entry = AuditEntry {
        action: MANAGE,
        resource: "lake".into(),
        change: Change::Ran,
    };
    if let Err(e) = caller.audit(entry).await {
        tracing::error!("lake tables: audit: {e}");
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    (StatusCode::ACCEPTED, Json(ListingQueued { job })).into_response()
}

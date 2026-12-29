//! Deleting a table of the lake (decisions 0055 and 0061).
//! `DELETE /quality/lake/tables/{namespace}/{table}` deletes a table of the
//! lake no dataset reads, and `DELETE /quality/lake/namespaces/{namespace}`
//! all of a namespace's tables, the namespace with the last. Each asks the
//! name typed again (`confirm`) and is audited. A dataset is deleted by
//! [`crate::dataset_delete_api`] (decision 0113).

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::delete;
use axum::{Extension, Json, Router};
use contracts::{AuditEntry, Caller, Change};
use serde::Deserialize;
use sqlx::PgPool;
use utoipa::{OpenApi, ToSchema};

use crate::catalog::Catalog;
use crate::lake::TableCatalog;
use crate::layers;
use crate::mapping::Mapping;
use crate::refusal::refuse;

/// Who may delete a loose table: whoever manages every dataset.
pub const MANAGE: &str = "quality:ManageDatasets";

#[derive(Clone)]
struct DeleteApi {
    pool: PgPool,
    catalog: Option<Arc<dyn Catalog>>,
    lake: Option<Arc<dyn TableCatalog>>,
}

/// `DELETE /quality/lake/tables/{namespace}/{table}` and `…/namespaces/{namespace}`,
/// with [`crate::bucket_leftovers`]' routes.
pub fn routes(
    pool: PgPool,
    catalog: Option<Arc<dyn Catalog>>,
    lake: Option<Arc<dyn TableCatalog>>,
) -> Router {
    // A layers bucket's leftovers too (crate::bucket_leftovers).
    let leftovers = crate::bucket_leftovers::routes(pool.clone(), catalog.clone(), lake.clone());
    Router::new()
        .route(
            "/quality/lake/tables/{namespace}/{table}",
            delete(delete_table),
        )
        .route(
            "/quality/lake/namespaces/{namespace}",
            delete(delete_namespace),
        )
        .with_state(DeleteApi {
            pool,
            catalog,
            lake,
        })
        .merge(leftovers)
}

/// The routes' OpenAPI paths and schemas.
#[derive(Debug, OpenApi)]
#[openapi(paths(delete_table, delete_namespace), components(schemas(Confirm)))]
pub struct DeleteDoc;

/// The name of what is deleted, typed again.
#[derive(Debug, Deserialize, ToSchema)]
pub struct Confirm {
    pub confirm: String,
}

/// Whether `namespace` is quality's own (`quality_gold`, `quality_ref`,
/// …): gold and the shared schemas every bucket's views and jobs read,
/// never deleted from here (a layers bucket's gold goes with its
/// leftovers, [`crate::bucket_leftovers`]).
fn platform_namespace(namespace: &str) -> bool {
    namespace.to_lowercase().starts_with("quality_")
}

/// Why a deletion stopped: its status and its word.
pub(crate) type Refusal = (StatusCode, &'static str);

/// The lake's table, deleted with its files; a lake there is none of is
/// nothing to delete.
pub(crate) async fn drop_from_lake(
    pool: &PgPool,
    lake: Option<&dyn TableCatalog>,
    namespace: &str,
    table: &str,
) -> Result<bool, Refusal> {
    let Some(lake) = lake else {
        return Ok(false);
    };
    // In its dataset's bucket (decision 0114, layers per bucket).
    let warehouse = crate::dataset_buckets::warehouse_of(pool, namespace)
        .await
        .map_err(|e| {
            tracing::error!("delete: the dataset's bucket: {e}");
            (StatusCode::SERVICE_UNAVAILABLE, "unavailable")
        })?;
    let dropped = lake
        .drop_table(&warehouse, namespace, table)
        .await
        .map_err(|e| {
            tracing::error!("delete: lake: {e}");
            (StatusCode::SERVICE_UNAVAILABLE, "lake_unavailable")
        })?;
    // The lake's last listing, without it.
    let forgotten = sqlx::query(
        "UPDATE quality.lake_tables SET tables = coalesce((SELECT jsonb_agg(t) FROM jsonb_array_elements(tables) t
           WHERE NOT (t->>'schema' = $1 AND t->>'name' = $2)), '[]'::jsonb)",
    )
    .bind(namespace)
    .bind(table)
    .execute(pool)
    .await;
    if let Err(e) = forgotten {
        tracing::error!("delete: lake listing: {e}");
    }
    // A dataset's layer table gone: its next cut prepares its tables again.
    if let Some(dataset) = crate::setup_forgets::dataset_of_namespace(namespace) {
        crate::setup_forgets::ask_all(pool, &[crate::setup_forgets::dataset_key(dataset)]).await;
    }
    Ok(dropped)
}

async fn audit(caller: &Caller, resource: String) -> Result<(), Refusal> {
    let entry = AuditEntry {
        action: MANAGE,
        resource,
        change: Change::Deleted,
    };
    caller.audit(entry).await.map_err(|e| {
        tracing::error!("delete: audit: {e}");
        (StatusCode::SERVICE_UNAVAILABLE, "audit_unavailable")
    })
}

/// Deletes a table of the lake no dataset reads.
#[utoipa::path(delete, path = "/quality/lake/tables/{namespace}/{table}", operation_id = "quality_delete_lake_table",
    tag = "cuts", params(("namespace" = String, Path), ("table" = String, Path)), request_body = Confirm,
    responses((status = 204, description = "Deleted"), (status = 401), (status = 403),
        (status = 404, description = "No such table in the lake"),
        (status = 409, description = "`in_use`: a dataset reads it; delete the dataset; `platform`: quality's own namespace"),
        (status = 422, description = "`confirm`: not `namespace.table`"), (status = 503)))]
async fn delete_table(
    State(api): State<DeleteApi>,
    Extension(caller): Extension<Caller>,
    Path((namespace, table)): Path<(String, String)>,
    Json(body): Json<Confirm>,
) -> Response {
    if !caller.can_every(MANAGE, "dataset") {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    if platform_namespace(&namespace) {
        return refuse(StatusCode::CONFLICT, "platform");
    }
    if body.confirm != format!("{namespace}.{table}") {
        return refuse(StatusCode::UNPROCESSABLE_ENTITY, "confirm");
    }
    let Some(catalog) = &api.catalog else {
        return crate::refusal::no_catalog();
    };
    let mappings = match catalog.mappings().await {
        Ok(m) => m,
        Err(e) => {
            tracing::error!("delete: catalog: {e}");
            return refuse(StatusCode::SERVICE_UNAVAILABLE, "catalog_unavailable");
        }
    };
    if read_by_dataset(&mappings, &namespace, &table) {
        return refuse(StatusCode::CONFLICT, "in_use");
    }
    match drop_from_lake(&api.pool, api.lake.as_deref(), &namespace, &table).await {
        Ok(true) => {}
        Ok(false) => return refuse(StatusCode::NOT_FOUND, "not_found"),
        Err((code, why)) => return refuse(code, why),
    }
    match audit(&caller, format!("lake/{namespace}.{table}")).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err((code, why)) => refuse(code, why),
    }
}

/// Whether a dataset reads `namespace.table` (its bronze or its silver
/// table), names compared as the lake keeps them (case ignored). A mapping
/// that does not parse cannot say which table it reads: it counts as
/// reading every table of its namespaces, so nothing it may read goes.
fn read_by_dataset(
    mappings: &[crate::catalog::DatasetMapping],
    namespace: &str,
    table: &str,
) -> bool {
    let same = |a: &str, b: &str| a.to_lowercase() == b.to_lowercase();
    let ours = |dataset: &str| {
        layers::namespaces(dataset)
            .iter()
            .any(|n| same(n, namespace))
    };
    mappings.iter().any(|m| match Mapping::parse(&m.yaml) {
        Ok(x) => (ours(&m.dataset) || ours(&x.dataset.value)) && same(&x.source.value, table),
        Err(_) => {
            let reads = ours(&m.dataset);
            if reads {
                tracing::warn!(
                    dataset = %m.dataset,
                    "delete: the mapping does not parse: its tables are kept"
                );
            }
            reads
        }
    })
}

/// Deletes every table of a namespace of the lake, and the namespace with
/// the last; none if a dataset reads one of them.
#[utoipa::path(delete, path = "/quality/lake/namespaces/{namespace}", operation_id = "quality_delete_lake_namespace",
    tag = "cuts", params(("namespace" = String, Path)), request_body = Confirm,
    responses((status = 204, description = "Deleted"), (status = 401), (status = 403),
        (status = 404, description = "No table in that namespace"),
        (status = 409, description = "`in_use`: a dataset reads one of its tables; delete the dataset; `platform`: quality's own namespace"),
        (status = 422, description = "`confirm`: not the namespace"), (status = 503)))]
async fn delete_namespace(
    State(api): State<DeleteApi>,
    Extension(caller): Extension<Caller>,
    Path(namespace): Path<String>,
    Json(body): Json<Confirm>,
) -> Response {
    if !caller.can_every(MANAGE, "dataset") {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    if platform_namespace(&namespace) {
        return refuse(StatusCode::CONFLICT, "platform");
    }
    if body.confirm != namespace {
        return refuse(StatusCode::UNPROCESSABLE_ENTITY, "confirm");
    }
    let Some(catalog) = &api.catalog else {
        return crate::refusal::no_catalog();
    };
    let Some(lake) = &api.lake else {
        return refuse(StatusCode::SERVICE_UNAVAILABLE, "catalog_unavailable");
    };
    let warehouse = match crate::dataset_buckets::warehouse_of(&api.pool, &namespace).await {
        Ok(w) => w,
        Err(e) => {
            tracing::error!("delete: the dataset's bucket: {e}");
            return refuse(StatusCode::SERVICE_UNAVAILABLE, "unavailable");
        }
    };
    let tables = match lake.tables(&warehouse, &namespace).await {
        Ok(t) if t.is_empty() => return refuse(StatusCode::NOT_FOUND, "not_found"),
        Ok(t) => t,
        Err(e) => {
            tracing::error!("delete: lake: {e}");
            return refuse(StatusCode::SERVICE_UNAVAILABLE, "lake_unavailable");
        }
    };
    let mappings = match catalog.mappings().await {
        Ok(m) => m,
        Err(e) => {
            tracing::error!("delete: catalog: {e}");
            return refuse(StatusCode::SERVICE_UNAVAILABLE, "catalog_unavailable");
        }
    };
    if tables
        .iter()
        .any(|t| read_by_dataset(&mappings, &namespace, t))
    {
        return refuse(StatusCode::CONFLICT, "in_use");
    }
    for table in &tables {
        if let Err((code, why)) =
            drop_from_lake(&api.pool, api.lake.as_deref(), &namespace, table).await
        {
            return refuse(code, why);
        }
    }
    match audit(&caller, format!("lake/{namespace}")).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err((code, why)) => refuse(code, why),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::DatasetMapping;

    fn mapping(dataset: &str, yaml: &str) -> DatasetMapping {
        DatasetMapping {
            dataset: dataset.into(),
            yaml: yaml.into(),
        }
    }

    const LOANS: &str =
        "dataset: loans\nsource: Loans_2026\nkey: [Id]\nfields:\n  Id: { column: id, type: text }\n";

    #[test]
    fn quality_s_own_namespaces_are_never_deleted_here() {
        assert!(platform_namespace("quality_gold"));
        assert!(platform_namespace("Quality_Ref"));
        assert!(!platform_namespace("clientes_bronze"));
    }

    #[test]
    fn a_table_read_under_another_case_is_read() {
        let m = [mapping("loans", LOANS)];
        assert!(read_by_dataset(&m, "loans_bronze", "loans_2026"));
        assert!(read_by_dataset(&m, "LOANS_silver", "LOANS_2026"));
        assert!(!read_by_dataset(&m, "loans_bronze", "other"));
        assert!(!read_by_dataset(&m, "cards_bronze", "loans_2026"));
    }

    #[test]
    fn a_mapping_that_does_not_parse_may_read_its_namespaces() {
        let m = [mapping("loans", "dataset: loans\nfields: [")];
        assert!(read_by_dataset(&m, "loans_bronze", "anything"));
        assert!(!read_by_dataset(&m, "cards_bronze", "anything"));
    }
}

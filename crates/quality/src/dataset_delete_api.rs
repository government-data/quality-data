//! Deleting a mapped table (decision 0113, amending 0055), its routes:
//!
//! | Route | Permission |
//! |---|---|
//! | `DELETE /quality/datasets/{dataset}` `{mode, confirm}` | `quality:ManageDatasets` on `dataset/<d>` and `quality:ApproveRules` on `catalog/<d>` |
//! | `GET /quality/datasets/{dataset}/deletion` | `quality:ManageDatasets` on `dataset/<d>` |
//! | `POST /quality/datasets/{dataset}/restore` | as the delete |
//!
//! `keep` takes the mapping and rules off `main` (one commit, so «Cambios
//! por exportar» shows it), switches its schedules off and keeps the rest;
//! a restore writes the same files back and opens a first cut. `all`, its
//! name typed again, also drops its bronze and silver tables (a files
//! dataset's rejects too), its rows
//! here, and queues its gold rows' removal. Both are refused while a cut
//! of it runs, while another dataset's rules read it, or while an
//! approved campaign covers it; both are audited with their mode.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Extension, Json, Router};
use contracts::{AuditEntry, Caller, Change};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgPool;
use utoipa::{OpenApi, ToSchema};

use crate::catalog::{Catalog, CatalogSnapshot};
use crate::dataset_delete::{self as del, Blocked, DeletionOut, Mode};
use crate::draft_catalog::DraftCatalog;
use crate::job_map::Drafts;
use crate::lake::TableCatalog;
use crate::layers;
use crate::mapping::Mapping;
use crate::refusal::refuse;

/// Managing the dataset: its mapping on `main`.
pub const MANAGE: &str = "quality:ManageDatasets";
/// Approving its rules: its rules files on `main`.
pub const APPROVE: &str = "quality:ApproveRules";

#[derive(Clone)]
struct Api {
    pool: PgPool,
    drafts: Arc<dyn DraftCatalog>,
    catalog: Option<Arc<dyn Catalog>>,
    lake: Option<Arc<dyn TableCatalog>>,
    publish: Option<Arc<dyn Drafts>>,
}

/// The routes, with what they reach.
pub fn routes(
    pool: PgPool,
    drafts: Arc<dyn DraftCatalog>,
    catalog: Option<Arc<dyn Catalog>>,
    lake: Option<Arc<dyn TableCatalog>>,
    publish: Option<Arc<dyn Drafts>>,
) -> Router {
    Router::new()
        .route("/quality/datasets/{dataset}", delete(delete_dataset))
        .route("/quality/datasets/{dataset}/deletion", get(deletion))
        .route("/quality/datasets/{dataset}/restore", post(restore))
        .with_state(Api {
            pool,
            drafts,
            catalog,
            lake,
            publish,
        })
}

/// The routes' OpenAPI paths and schemas.
#[derive(Debug, OpenApi)]
#[openapi(
    paths(delete_dataset, deletion, restore),
    components(schemas(DeleteDataset, Mode, DeletionOut, RestoredOut))
)]
pub struct DatasetDeleteDoc;

/// How to delete, and the dataset's name typed again (needed for `all`).
#[derive(Debug, Deserialize, ToSchema)]
pub struct DeleteDataset {
    /// `keep` or `all`; `all` when absent.
    #[serde(default)]
    pub mode: Option<Mode>,
    #[serde(default)]
    pub confirm: String,
}

/// What a restore wrote back.
#[derive(Debug, Serialize, ToSchema)]
pub struct RestoredOut {
    pub dataset: String,
    pub rules_files: usize,
    pub fields: usize,
}

fn may_delete(caller: &Caller, dataset: &str) -> bool {
    caller.can(MANAGE, &format!("dataset/{dataset}"))
        && caller.can(APPROVE, &format!("catalog/{dataset}"))
}

fn failed(what: &str, e: &str) -> Response {
    tracing::error!("dataset delete: {what}: {e}");
    refuse(StatusCode::SERVICE_UNAVAILABLE, "unavailable")
}

fn blocked(b: Blocked) -> Response {
    let (error, names) = match b {
        Blocked::Running => ("running", Vec::new()),
        Blocked::Referenced(by) => ("referenced", by),
        Blocked::Campaigns(c) => ("campaign_active", c),
    };
    (
        StatusCode::CONFLICT,
        Json(json!({ "error": error, "names": names })),
    )
        .into_response()
}

/// A refusal on its way out, boxed: a response is large.
type Refused = Box<Response>;

async fn audit(caller: &Caller, dataset: &str, what: &str, change: Change) -> Result<(), Refused> {
    let entry = AuditEntry {
        action: MANAGE,
        resource: format!("dataset/{dataset}/{what}"),
        change,
    };
    caller.audit(entry).await.map_err(|e| {
        tracing::error!("dataset delete: audit: {e}");
        Box::new(refuse(StatusCode::SERVICE_UNAVAILABLE, "audit_unavailable"))
    })
}

/// The dataset's files: on `main`, else those a `keep` deletion kept (an
/// `all` deletion may follow a `keep` one).
async fn files_of(
    api: &Api,
    catalog: &dyn Catalog,
    dataset: &str,
) -> Result<Option<(CatalogSnapshot, bool)>, Refused> {
    match catalog.snapshot(dataset).await {
        Ok(Some(s)) => return Ok(Some((s, true))),
        Ok(None) => {}
        Err(e) => return Err(Box::new(failed("catalog", &e))),
    }
    let newest = del::newest(&api.pool, dataset)
        .await
        .map_err(|e| Box::new(failed("deletions", &e.to_string())))?;
    let Some(d) = newest else { return Ok(None) };
    let kept = del::kept(catalog, &d)
        .await
        .map_err(|e| Box::new(failed("catalog history", &e)))?;
    Ok(kept.map(|s| (s, false)))
}

/// Deletes a mapped table, keeping its metadata or not.
#[utoipa::path(delete, path = "/quality/datasets/{dataset}", operation_id = "quality_delete_dataset",
    tag = "cuts", params(("dataset" = String, Path)), request_body = DeleteDataset,
    responses((status = 200, body = DeletionOut), (status = 401),
        (status = 403, description = "Needs ManageDatasets and ApproveRules on it"),
        (status = 404, description = "No such dataset on `main` (nor kept, for `all`)"),
        (status = 409, description = "`running`, `referenced` or `campaign_active` (`names`: who)"),
        (status = 422, description = "`confirm`: not its name (`all`)"), (status = 503)))]
async fn delete_dataset(
    State(api): State<Api>,
    Extension(caller): Extension<Caller>,
    Path(dataset): Path<String>,
    Json(body): Json<DeleteDataset>,
) -> Response {
    if !may_delete(&caller, &dataset) {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    let mode = body.mode.unwrap_or(Mode::All);
    if mode == Mode::All && body.confirm != dataset {
        return refuse(StatusCode::UNPROCESSABLE_ENTITY, "confirm");
    }
    let Some(catalog) = api.catalog.clone() else {
        return crate::refusal::no_catalog();
    };
    let (snapshot, on_main) = match files_of(&api, catalog.as_ref(), &dataset).await {
        Ok(Some(found)) => found,
        Ok(None) => return refuse(StatusCode::NOT_FOUND, "not_found"),
        Err(r) => return *r,
    };
    if mode == Mode::Keep && !on_main {
        return refuse(StatusCode::NOT_FOUND, "not_found");
    }
    match del::blocked(&api.pool, catalog.as_ref(), &dataset).await {
        Ok(None) => {}
        Ok(Some(b)) => return blocked(b),
        Err(e) => return failed("checks", &e),
    }
    if mode == Mode::All {
        // The lake first: what is left of a deletion stopped halfway is
        // found and deleted again (decision 0055, point 5).
        if let Ok(table) = Mapping::parse(&snapshot.mapping).map(|m| m.source.value) {
            // A files dataset's rejects sit beside its bronze table
            // (`<table>_rejects`): left behind, its bucket would hold tables
            // for good (decision 0114). Nothing there, nothing dropped.
            let [bronze, silver] = layers::namespaces(&dataset);
            let rejects = format!("{table}_rejects");
            let drops = [(&bronze, &table), (&bronze, &rejects), (&silver, &table)];
            for (namespace, table) in drops {
                if let Err((code, why)) = crate::delete_api::drop_from_lake(
                    &api.pool,
                    api.lake.as_deref(),
                    namespace,
                    table,
                )
                .await
                {
                    return refuse(code, why);
                }
            }
        }
    }
    let mut tx = match api.pool.begin().await {
        Ok(tx) => tx,
        Err(e) => return failed("begin", &e.to_string()),
    };
    let written = match mode {
        Mode::Keep => del::keep(&mut tx, &dataset, &snapshot.commit, &caller.account).await,
        Mode::All => del::all(&mut tx, &dataset, &caller.account).await,
    };
    if let Err(e) = written {
        return failed("rows", &e.to_string());
    }
    // Off `main` before the rows commit: a catalog that refuses leaves
    // PostgreSQL as it was.
    if on_main {
        let author = format!("{0} <{0}@accounts.invalid>", caller.account);
        if let Err(e) = api.drafts.remove_dataset(&dataset, &author).await {
            tracing::error!("dataset delete: catalog: {e}");
            return crate::refusal::catalog_failed(&e);
        }
    }
    if let Err(e) = tx.commit().await {
        return failed("commit", &e.to_string());
    }
    let what = match mode {
        Mode::Keep => "deleted-keeping-metadata",
        Mode::All => "deleted-for-good",
    };
    if let Err(r) = audit(&caller, &dataset, what, Change::Deleted).await {
        return *r;
    }
    tracing::info!(dataset, mode = mode.as_str(), "dataset deleted");
    match out(&api, catalog.as_ref(), &dataset).await {
        Ok(Some(o)) => Json(o).into_response(),
        Ok(None) => StatusCode::NO_CONTENT.into_response(),
        Err(r) => *r,
    }
}

/// The dataset's newest deletion, as answered.
async fn out(
    api: &Api,
    catalog: &dyn Catalog,
    dataset: &str,
) -> Result<Option<DeletionOut>, Refused> {
    let newest = del::newest(&api.pool, dataset)
        .await
        .map_err(|e| Box::new(failed("deletions", &e.to_string())))?;
    let Some(d) = newest else { return Ok(None) };
    let mode = if d.mode == "keep" {
        Mode::Keep
    } else {
        Mode::All
    };
    let mut o = DeletionOut {
        dataset: d.dataset.clone(),
        mode,
        deleted_at: d.deleted_at,
        deleted_by: d.deleted_by.clone(),
        state: String::new(),
        rules_files: Vec::new(),
        fields: 0,
    };
    o.state = match mode {
        Mode::All => del::gold_state(&api.pool, &d)
            .await
            .map_err(|e| Box::new(failed("jobs", &e.to_string())))?
            .into(),
        Mode::Keep if d.restored_at.is_some() => "restored".into(),
        Mode::Keep => {
            if let Some(s) = del::kept(catalog, &d)
                .await
                .map_err(|e| Box::new(failed("catalog history", &e)))?
            {
                o.rules_files = s.rules.iter().map(|r| r.file.clone()).collect();
                o.fields = Mapping::parse(&s.mapping).map_or(0, |m| m.fields.len());
            }
            "kept".into()
        }
    };
    Ok(Some(o))
}

/// The dataset's newest deletion: kept to map again, or being removed.
#[utoipa::path(get, path = "/quality/datasets/{dataset}/deletion", operation_id = "quality_dataset_deletion",
    tag = "cuts", params(("dataset" = String, Path)),
    responses((status = 200, body = DeletionOut), (status = 401), (status = 403),
        (status = 204, description = "Never deleted: no body (a new table's map form asks before it exists)"),
        (status = 503)))]
async fn deletion(
    State(api): State<Api>,
    Extension(caller): Extension<Caller>,
    Path(dataset): Path<String>,
) -> Response {
    if !caller.can(MANAGE, &format!("dataset/{dataset}")) {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    let Some(catalog) = api.catalog.clone() else {
        return crate::refusal::no_catalog();
    };
    match out(&api, catalog.as_ref(), &dataset).await {
        Ok(Some(o)) => Json(o).into_response(),
        // Not a refusal: a name never deleted is the usual answer (as the
        // core's `GET /drafts/{key}` with no draft), no error in the
        // browser's console.
        Ok(None) => StatusCode::NO_CONTENT.into_response(),
        Err(r) => *r,
    }
}

/// Writes back what a `keep` deletion kept and opens a first cut.
#[utoipa::path(post, path = "/quality/datasets/{dataset}/restore", operation_id = "quality_restore_dataset",
    tag = "cuts", params(("dataset" = String, Path)),
    responses((status = 200, body = RestoredOut), (status = 401), (status = 403),
        (status = 404, description = "`not_kept`: its newest deletion kept nothing to restore"),
        (status = 409, description = "`dataset_exists`: it is on `main`"), (status = 503)))]
async fn restore(
    State(api): State<Api>,
    Extension(caller): Extension<Caller>,
    Path(dataset): Path<String>,
) -> Response {
    if !may_delete(&caller, &dataset) {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    let (Some(catalog), Some(publish)) = (api.catalog.clone(), api.publish.clone()) else {
        return crate::refusal::no_catalog();
    };
    match catalog.snapshot(&dataset).await {
        Ok(None) => {}
        Ok(Some(_)) => return refuse(StatusCode::CONFLICT, "dataset_exists"),
        Err(e) => return failed("catalog", &e),
    }
    let d = match del::newest(&api.pool, &dataset).await {
        Ok(Some(d)) => d,
        Ok(None) => return refuse(StatusCode::NOT_FOUND, "not_kept"),
        Err(e) => return failed("deletions", &e.to_string()),
    };
    let kept = match del::kept(catalog.as_ref(), &d).await {
        Ok(Some(s)) => s,
        Ok(None) => return refuse(StatusCode::NOT_FOUND, "not_kept"),
        Err(e) => return failed("catalog history", &e),
    };
    let rules: Vec<(String, String)> = kept
        .rules
        .iter()
        .map(|r| (r.file.clone(), r.yaml.clone()))
        .collect();
    let mut tx = match api.pool.begin().await {
        Ok(tx) => tx,
        Err(e) => return failed("begin", &e.to_string()),
    };
    if let Err(e) = del::restored(&mut tx, &d, &caller.account).await {
        return failed("rows", &e.to_string());
    }
    match publish.publish(&dataset, &kept.mapping, &rules).await {
        Ok(Some(_)) => {}
        Ok(None) => return refuse(StatusCode::CONFLICT, "dataset_exists"),
        Err(e) => {
            tracing::error!("dataset restore: catalog: {e}");
            return crate::refusal::catalog_failed(&e);
        }
    }
    if let Err(e) = tx.commit().await {
        return failed("commit", &e.to_string());
    }
    if let Err(e) = crate::job_map::first_cut(&api.pool, &dataset, Some(&caller.account)).await {
        tracing::warn!(dataset, "dataset restore: its first cut: {e}");
    }
    if let Err(r) = audit(&caller, &dataset, "restored", Change::Created).await {
        return *r;
    }
    let fields = Mapping::parse(&kept.mapping).map_or(0, |m| m.fields.len());
    Json(RestoredOut {
        dataset,
        rules_files: rules.len(),
        fields,
    })
    .into_response()
}

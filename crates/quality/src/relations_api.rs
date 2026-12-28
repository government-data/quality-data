//! A table's relations from its properties, in the module's `user_router`:
//! `GET /quality/datasets/{dataset}/relations` lists the table's global
//! rules' references (the other table, its key, `where`, and the table's
//! fields the rules join to it, [`crate::relations`]) and the other tables
//! whose rules read this one (the inverse; the same reading a deletion's
//! refusal makes). Read with `quality:ViewRules` or
//! `quality:ViewPipelines` on the table; the tables reading it that the
//! caller may not view are only counted.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Extension, Json, Router};
use contracts::Caller;
use serde::Serialize;
use utoipa::{OpenApi, ToSchema};

use crate::draft_api::DraftCatalog;
use crate::refusal::refuse;
use crate::relations::{self, Relation};
use crate::rules_api;
use crate::source::valid_name;

const VIEW_RULES: &str = "quality:ViewRules";
const VIEW_PIPELINES: &str = "quality:ViewPipelines";

/// `GET /quality/datasets/{dataset}/relations`.
pub fn routes(catalog: Arc<dyn DraftCatalog>) -> Router {
    Router::new()
        .route("/quality/datasets/{dataset}/relations", get(read))
        .with_state(catalog)
}

/// The route's OpenAPI path and schemas.
#[derive(Debug, OpenApi)]
#[openapi(paths(read), components(schemas(RelationsOut, RelationOut, ReaderOut)))]
pub struct RelationsDoc;

/// What the table reads and what reads it.
#[derive(Debug, Serialize, ToSchema)]
pub struct RelationsOut {
    /// The global rules' references, by name.
    pub references: Vec<RelationOut>,
    /// The other tables' references to this one the caller may view, by
    /// table and reference.
    pub readers: Vec<ReaderOut>,
    /// Tables reading this one the caller may not view.
    pub hidden_readers: u32,
}

/// A reference of the table's global rules.
#[derive(Debug, Serialize, ToSchema)]
pub struct RelationOut {
    /// Its name in the global rules.
    pub name: String,
    /// The other table and its key.
    pub dataset: String,
    pub key: String,
    /// Its `where`, as written; none: every record of the other table.
    #[serde(rename = "where")]
    pub filter: Option<String>,
    /// The table's fields the rules join to it by its key; empty: no rule
    /// says which (not derivable).
    pub fields: Vec<String>,
    /// The rules that say it.
    pub rules: Vec<String>,
    /// The other table is in the catalog.
    pub exists: bool,
    /// The caller may open the other table's properties.
    pub visible: bool,
}

/// Another table's reference to this one.
#[derive(Debug, Serialize, ToSchema)]
pub struct ReaderOut {
    /// The table reading this one.
    pub dataset: String,
    /// Its reference's name, this table's key and `where`.
    pub reference: String,
    pub key: String,
    #[serde(rename = "where")]
    pub filter: Option<String>,
    /// Its fields joined to this table's key; empty: not derivable.
    pub fields: Vec<String>,
}

fn can_view(caller: &Caller, dataset: &str) -> bool {
    caller.can(VIEW_RULES, &format!("catalog/{dataset}"))
        || caller.can(VIEW_PIPELINES, &format!("pipeline/{dataset}"))
}

/// A dataset's relations on `main`; none if it has no files there.
async fn of(
    catalog: &dyn DraftCatalog,
    dataset: &str,
) -> Result<Option<Vec<Relation>>, (StatusCode, &'static str)> {
    let Some(files) = rules_api::on_main(catalog, dataset).await? else {
        return Ok(None);
    };
    let globals = rules_api::global_rules(&files.rules);
    let all = files.rules.iter().map(|(_, yaml)| yaml.as_str());
    Ok(Some(relations::relations(globals, all)))
}

/// A table's references and the tables reading it.
#[utoipa::path(get, path = "/quality/datasets/{dataset}/relations",
    operation_id = "quality_read_relations", tag = "rules",
    params(("dataset" = String, Path)),
    responses((status = 200, body = RelationsOut), (status = 401), (status = 403),
        (status = 404), (status = 503)))]
async fn read(
    State(catalog): State<Arc<dyn DraftCatalog>>,
    Extension(caller): Extension<Caller>,
    Path(dataset): Path<String>,
) -> Response {
    if !valid_name(&dataset) || !can_view(&caller, &dataset) {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    let own = match of(catalog.as_ref(), &dataset).await {
        Ok(Some(own)) => own,
        Ok(None) => return refuse(StatusCode::NOT_FOUND, "not_found"),
        Err((code, why)) => return refuse(code, why),
    };
    let names: Vec<String> = match catalog.mappings().await {
        Ok(all) => all
            .unwrap_or_default()
            .into_iter()
            .map(|m| m.dataset)
            .collect(),
        Err(e) => {
            tracing::error!("relations: catalog: {e}");
            return refuse(
                StatusCode::SERVICE_UNAVAILABLE,
                crate::refusal::catalog_code(&e),
            );
        }
    };
    let mut readers = Vec::new();
    let mut hidden_readers = 0u32;
    for other in names.iter().filter(|n| **n != dataset) {
        let theirs = match of(catalog.as_ref(), other).await {
            Ok(Some(theirs)) => theirs,
            Ok(None) => continue,
            Err((code, why)) => return refuse(code, why),
        };
        let reading: Vec<Relation> = theirs
            .into_iter()
            .filter(|r| r.reference.dataset == dataset)
            .collect();
        if reading.is_empty() {
            continue;
        }
        if !can_view(&caller, other) {
            hidden_readers += 1;
            continue;
        }
        readers.extend(reading.into_iter().map(|r| ReaderOut {
            dataset: other.clone(),
            reference: r.reference.name,
            key: r.reference.key,
            filter: r.reference.filter,
            fields: r.fields,
        }));
    }
    let references = own
        .into_iter()
        .map(|r| RelationOut {
            exists: names.contains(&r.reference.dataset),
            visible: can_view(&caller, &r.reference.dataset),
            name: r.reference.name,
            dataset: r.reference.dataset,
            key: r.reference.key,
            filter: r.reference.filter,
            fields: r.fields,
            rules: r.rules,
        })
        .collect();
    Json(RelationsOut {
        references,
        readers,
        hidden_readers,
    })
    .into_response()
}

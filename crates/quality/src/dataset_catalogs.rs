//! Where each dataset's layers are read through Trino (decision 0114,
//! layers per bucket; the user's ruling of 2026-12-23: quality tells the
//! analytics module which catalog each dataset's tables are in, so a
//! configuration release's dashboards keep writing neutral names).
//!
//! `GET /internal/quality/v1/dataset-catalogs`, with a machine token of the
//! core's provider (audience `core`) of a module that requires
//! `quality-results` ([`crate::results_callers`]):
//!
//! ```json
//! { "default": "gold_qd_lake",
//!   "datasets": [ { "dataset": "clientes", "bucket": "datos-b",
//!                   "catalog": "gold_datos_b",
//!                   "schemas": ["clientes_bronze", "clientes_silver"] } ] }
//! ```
//!
//! Every dataset that has layers (a cut past `prepare`) or a layers bucket
//! (`quality.dataset_buckets`), with its bucket (`qd-lake` named as any
//! other: core decision 0112's amendment of 2026-12-23), the gold catalog
//! people read it through (`gold_qd_lake` for `qd-lake`) and its layer
//! schemas. Names only: no row, no secret. Pure [`document`]; the route
//! reads the two sets.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use axum::{
    extract::State,
    http::{header::AUTHORIZATION, HeaderMap, StatusCode},
    routing::get,
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgPool;

use crate::job_grants::is_name;
use crate::layers_bucket::{layer_schemas, Catalogs};
use crate::machine_tokens::MachineTokens;

/// The route.
pub const PATH: &str = "/internal/quality/v1/dataset-catalogs";

/// One dataset's place.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DatasetCatalog {
    pub dataset: String,
    /// Its layers bucket, `qd-lake` included.
    pub bucket: String,
    /// The gold catalog people read its layers through.
    pub catalog: String,
    /// Its layer schemas, in that catalog.
    pub schemas: Vec<String>,
}

/// What the route answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Document {
    /// `qd-lake`'s gold catalog, which the analytics connection opens on;
    /// every bucket's `quality_gold` views read every bucket's rows, so a
    /// neutral `quality_gold.v_…` reads the same in any gold catalog.
    pub default: String,
    pub datasets: Vec<DatasetCatalog>,
}

/// The document of the datasets with layers (`with_layers`) and of those
/// in a layers bucket (`buckets`, dataset → bucket): each dataset once, by
/// name; a name that is no dataset's, or a bucket that could not hold
/// layers (never written so), left out.
pub fn document(with_layers: &BTreeSet<String>, buckets: &BTreeMap<String, String>) -> Document {
    let names: BTreeSet<&String> = with_layers.iter().chain(buckets.keys()).collect();
    let datasets = names
        .into_iter()
        .filter(|d| is_name(d))
        .filter_map(|d| {
            let bucket = buckets.get(d).cloned();
            let catalogs = Catalogs::of(bucket.as_deref())?;
            Some(DatasetCatalog {
                dataset: d.clone(),
                bucket: bucket.unwrap_or_else(|| crate::layers_bucket::PLATFORM.to_string()),
                catalog: catalogs.gold,
                schemas: layer_schemas(d).to_vec(),
            })
        })
        .collect();
    Document {
        default: Catalogs::platform().gold,
        datasets,
    }
}

/// The datasets with layers ([`crate::dataset_buckets::CUTS_WITH_LAYERS`]).
async fn with_layers(pool: &PgPool) -> Result<BTreeSet<String>, sqlx::Error> {
    let rows: Vec<String> = sqlx::query_scalar(&format!(
        "SELECT DISTINCT dataset FROM ({}) c",
        crate::dataset_buckets::CUTS_WITH_LAYERS
    ))
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

/// The document, read now.
pub async fn read(pool: &PgPool) -> Result<Document, sqlx::Error> {
    let layers = with_layers(pool).await?;
    let buckets = crate::dataset_buckets::all(pool).await?;
    Ok(document(&layers, &buckets))
}

#[derive(Clone)]
struct Api {
    pool: PgPool,
    tokens: Arc<dyn MachineTokens>,
}

/// `GET /internal/quality/v1/dataset-catalogs`.
pub fn routes(pool: PgPool, tokens: Arc<dyn MachineTokens>) -> Router {
    Router::new()
        .route(PATH, get(catalogs_of))
        .with_state(Api { pool, tokens })
}

async fn catalogs_of(
    State(api): State<Api>,
    headers: HeaderMap,
) -> Result<Json<Document>, (StatusCode, Json<serde_json::Value>)> {
    let token = headers
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    if token.and_then(|t| api.tokens.client(t)).is_none() {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "unauthorized" })),
        ));
    }
    read(&api.pool).await.map(Json).map_err(|e| {
        tracing::error!("dataset catalogs: {e}");
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": "unavailable" })),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn set(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn each_dataset_reads_its_buckets_gold_qd_lake_s_named_too() {
        let buckets: BTreeMap<String, String> = [
            ("clientes".to_string(), "datos-b".to_string()),
            ("asesores".to_string(), "datos-a".to_string()),
        ]
        .into();
        let d = document(&set(&["clientes", "detallado"]), &buckets);
        assert_eq!(d.default, "gold_qd_lake");
        let by: BTreeMap<_, _> = d.datasets.iter().map(|c| (c.dataset.as_str(), c)).collect();
        assert_eq!(by.len(), 3, "asesores mapped, not prepared yet");
        assert_eq!(by["clientes"].catalog, "gold_datos_b");
        assert_eq!(by["clientes"].bucket, "datos-b");
        assert_eq!(
            by["clientes"].schemas,
            ["clientes_bronze", "clientes_silver"]
        );
        assert_eq!(by["asesores"].catalog, "gold_datos_a");
        assert_eq!(
            (
                by["detallado"].catalog.as_str(),
                by["detallado"].bucket.as_str()
            ),
            ("gold_qd_lake", "qd-lake")
        );
    }

    #[test]
    fn a_name_or_bucket_that_is_none_is_left_out() {
        let buckets: BTreeMap<String, String> = [
            ("bad".to_string(), "qd-lake-x".to_string()),
            ("x".to_string(), "qd-lake".to_string()),
        ]
        .into();
        let d = document(&set(&["Not-A-Name", "x"]), &buckets);
        assert_eq!(d.datasets.len(), 1);
        assert_eq!(d.datasets[0].catalog, "gold_qd_lake");
        assert_eq!(
            d.datasets[0].bucket, "qd-lake",
            "qd-lake named as any bucket"
        );
    }

    proptest! {
        #[test]
        fn every_dataset_once_with_its_own_schemas_in_one_catalog(
            layers in proptest::collection::btree_set("[a-z][a-z0-9_]{0,10}", 0..8),
            buckets in proptest::collection::btree_map("[a-z][a-z0-9_]{0,10}", "[a-l][a-z0-9-]{1,6}[a-z0-9]", 0..8),
        ) {
            let d = document(&layers, &buckets);
            let names: Vec<&str> = d.datasets.iter().map(|c| c.dataset.as_str()).collect();
            let unique: BTreeSet<&str> = names.iter().copied().collect();
            prop_assert_eq!(names.len(), unique.len());
            let wanted: BTreeSet<&str> = layers.iter().chain(buckets.keys()).map(String::as_str).collect();
            prop_assert_eq!(unique, wanted);
            let mut schemas = BTreeSet::new();
            for c in &d.datasets {
                for s in &c.schemas {
                    prop_assert!(s.starts_with(&c.dataset));
                    prop_assert!(schemas.insert((c.catalog.clone(), s.clone())), "a schema twice");
                }
                match buckets.get(&c.dataset) {
                    Some(b) => {
                        let gold = format!("gold_{}", b.replace('-', "_"));
                        prop_assert_eq!(&c.catalog, &gold);
                    }
                    None => prop_assert_eq!(c.catalog.as_str(), "gold_qd_lake"),
                }
            }
        }
    }
}

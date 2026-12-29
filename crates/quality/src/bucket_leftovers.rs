//! A layers bucket's leftovers (decision 0114, layers per bucket): the
//! layer tables no dataset owns there, left by deleted datasets, a test,
//! or gold installed in a bucket no dataset was ever mapped into. While a
//! bucket holds tables the core refuses to unmark it
//! (`lake_data_bucket_has_tables`).
//!
//! - `GET /quality/lake/leftovers`: every layers bucket quality knows of
//!   (the last install's, the datasets', the retired ones; never
//!   `qd-lake`), its datasets and its leftovers, namespace by namespace.
//! - `DELETE /quality/lake/leftovers/{bucket}` with the bucket's name typed
//!   again (`confirm`): drops its leftover bronze and silver tables (and
//!   any other namespace no dataset owns) at once, audited. Gold
//!   (`quality_gold`) is a leftover only when no dataset lives there; it is
//!   read by every bucket's views, so it is not dropped then and there:
//!   the bucket is retired (`quality.retired_layers_buckets`), gold's
//!   install leaves it out ([`retired`]), and once an install done without
//!   it its gold tables are dropped by the server's minute loop
//!   ([`drop_retired_gold`]). Then the core unmarks it.
//!
//! Who: whoever manages every dataset (the administrators), as for a loose
//! lake table (decision 0055).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get};
use axum::{Extension, Json, Router};
use contracts::{AuditEntry, Caller, Change};
use serde::Serialize;
use sqlx::PgPool;
use utoipa::{OpenApi, ToSchema};

use crate::catalog::Catalog;
use crate::delete_api::{Confirm, MANAGE};
use crate::lake::TableCatalog;
use crate::layers_bucket::{layer_schemas, may_hold_layers, PLATFORM};
use crate::mapping::Mapping;
use crate::refusal::refuse;

/// Gold's namespace in every layers bucket.
pub const GOLD: &str = "quality_gold";

/// Who owns what in a bucket: the datasets that live there, and whether
/// one of its mappings could not be read (then gold is kept).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Owners {
    pub datasets: BTreeSet<String>,
    pub unsure: bool,
}

/// A namespace's tables no dataset owns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Leftover {
    pub namespace: String,
    pub tables: Vec<String>,
}

/// The leftovers among `namespaces` (each with its tables): every
/// namespace but the owned datasets' layer schemas (names compared as the
/// lake keeps them, case ignored), and gold while a dataset lives there
/// or one mapping could not be read. A namespace with no table is none.
pub fn leftovers(namespaces: &[(String, Vec<String>)], owners: &Owners) -> Vec<Leftover> {
    let owned: BTreeSet<String> = owners
        .datasets
        .iter()
        .flat_map(|d| layer_schemas(d))
        .map(|s| s.to_lowercase())
        .collect();
    let keep_gold = owners.unsure || !owners.datasets.is_empty();
    namespaces
        .iter()
        .filter(|(ns, tables)| {
            let n = ns.to_lowercase();
            !tables.is_empty() && !owned.contains(&n) && !(keep_gold && n == GOLD)
        })
        .map(|(ns, tables)| Leftover {
            namespace: ns.clone(),
            tables: tables.clone(),
        })
        .collect()
}

/// The datasets living in `bucket`: those recorded there and those whose
/// mapping names it; a mapping that does not parse may name it, so its
/// dataset counts and the bucket is `unsure`. A dataset deleted for good
/// whose gold is gone has left it (the deletions settled first,
/// [`crate::dataset_delete::settle`]), the moment its deletion says
/// `removed`.
async fn owners(
    pool: &PgPool,
    catalog: &dyn Catalog,
    bucket: &str,
) -> Result<Owners, &'static str> {
    crate::dataset_delete::settle(pool).await.map_err(|e| {
        tracing::error!("leftovers: settling deletions: {e}");
        "unavailable"
    })?;
    let mut o = Owners::default();
    for (d, b) in crate::dataset_buckets::all(pool)
        .await
        .map_err(|_| "unavailable")?
    {
        if b == bucket {
            o.datasets.insert(d);
        }
    }
    let mappings = catalog.mappings().await.map_err(|e| {
        tracing::error!("leftovers: catalog: {e}");
        "catalog_unavailable"
    })?;
    for m in mappings {
        match Mapping::parse(&m.yaml) {
            Ok(x) if x.bucket.as_deref() == Some(bucket) => {
                o.datasets.insert(m.dataset.clone());
                o.datasets.insert(x.dataset.value.clone());
            }
            Ok(_) => {}
            Err(_) => {
                o.datasets.insert(m.dataset.clone());
                o.unsure = true;
            }
        }
    }
    Ok(o)
}

/// Whether a dataset of `o` is deleted for good and its gold still being
/// removed (`removing`): it leaves the bucket once that is done.
async fn removing(pool: &PgPool, o: &Owners) -> Result<bool, sqlx::Error> {
    for d in &o.datasets {
        let Some(deletion) = crate::dataset_delete::newest(pool, d).await? else {
            continue;
        };
        if deletion.mode == "all"
            && crate::dataset_delete::gold_state(pool, &deletion).await? == "removing"
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The buckets retired, by name.
pub async fn retired(pool: &PgPool) -> Result<BTreeSet<String>, sqlx::Error> {
    let rows: Vec<String> = sqlx::query_scalar("SELECT bucket FROM quality.retired_layers_buckets")
        .fetch_all(pool)
        .await?;
    Ok(rows.into_iter().collect())
}

/// Takes `bucket` back: a dataset is recorded there again.
pub async fn take_back(pool: &PgPool, bucket: &str) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM quality.retired_layers_buckets WHERE bucket = $1")
        .bind(bucket)
        .execute(pool)
        .await
        .map(|_| ())
}

/// A bucket's namespaces, each with its tables.
async fn namespaces_of(
    lake: &dyn TableCatalog,
    bucket: &str,
) -> Result<Vec<(String, Vec<String>)>, String> {
    let mut names = lake.namespaces(bucket).await?;
    names.sort();
    let mut out = Vec::with_capacity(names.len());
    for ns in names {
        let mut tables = lake.tables(bucket, &ns).await?;
        tables.sort();
        out.push((ns, tables));
    }
    Ok(out)
}

/// Drops the gold of every retired bucket once gold's last install done
/// left it out and none is under way, then records it; then its gold
/// namespace with the views left in it ([`TableCatalog::drop_namespace`]),
/// so the core may unmark the bucket. A bucket a dataset lives in again is
/// taken back instead. The buckets left with no gold namespace (they may
/// be unmarked); a namespace the lake did not drop is tried again at the
/// next round.
pub async fn drop_retired_gold(
    pool: &PgPool,
    lake: &dyn TableCatalog,
) -> Result<Vec<String>, String> {
    let pending: Vec<(String, bool)> = sqlx::query_as(
        "SELECT bucket, gold_dropped_at IS NOT NULL FROM quality.retired_layers_buckets
          WHERE namespace_dropped_at IS NULL",
    )
    .fetch_all(pool)
    .await
    .map_err(|e| e.to_string())?;
    if pending.is_empty() {
        return Ok(Vec::new());
    }
    let living: BTreeSet<String> = crate::dataset_buckets::all(pool)
        .await
        .map_err(|e| e.to_string())?
        .into_values()
        .collect();
    let under_way: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM quality.jobs WHERE kind = $1 AND state IN ('queued', 'running'))",
    )
    .bind(crate::gold_install::KIND)
    .fetch_one(pool)
    .await
    .map_err(|e| e.to_string())?;
    let installed = crate::gold_install::installed_layers(pool)
        .await
        .map_err(|e| e.to_string())?;
    let mut freed = Vec::new();
    for (bucket, gold_dropped) in pending {
        if living.contains(&bucket) {
            take_back(pool, &bucket).await.map_err(|e| e.to_string())?;
            continue;
        }
        if !gold_dropped {
            if under_way || installed.contains(&bucket) {
                continue;
            }
            for table in lake.tables(&bucket, GOLD).await? {
                lake.drop_table(&bucket, GOLD, &table).await?;
            }
            forget_listed(pool, &bucket, GOLD, None).await;
            sqlx::query(
                "UPDATE quality.retired_layers_buckets SET gold_dropped_at = now() WHERE bucket = $1",
            )
            .bind(&bucket)
            .execute(pool)
            .await
            .map_err(|e| e.to_string())?;
            tracing::info!(bucket, "a retired layers bucket's gold dropped");
        }
        // Its tables gone, the views keep the namespace: dropped with them.
        match lake.drop_namespace(&bucket, GOLD).await {
            Ok(_) => {}
            Err(e) => {
                tracing::warn!(
                    bucket,
                    "a retired layers bucket's gold namespace not dropped: {e}"
                );
                continue;
            }
        }
        sqlx::query(
            "UPDATE quality.retired_layers_buckets SET namespace_dropped_at = now() WHERE bucket = $1",
        )
        .bind(&bucket)
        .execute(pool)
        .await
        .map_err(|e| e.to_string())?;
        tracing::info!(
            bucket,
            "a retired layers bucket's gold namespace dropped with its views"
        );
        freed.push(bucket);
    }
    Ok(freed)
}

/// The lake's last listing without `bucket`'s `namespace` (or only its
/// `table`). Best effort: logged on failure.
async fn forget_listed(pool: &PgPool, bucket: &str, namespace: &str, table: Option<&str>) {
    let forgotten = sqlx::query(
        "UPDATE quality.lake_tables SET tables = coalesce((SELECT jsonb_agg(t) FROM jsonb_array_elements(tables) t
           WHERE NOT (coalesce(t->>'bucket', $1) = $2 AND t->>'schema' = $3
                      AND ($4::text IS NULL OR t->>'name' = $4))), '[]'::jsonb)",
    )
    .bind(PLATFORM)
    .bind(bucket)
    .bind(namespace)
    .bind(table)
    .execute(pool)
    .await;
    if let Err(e) = forgotten {
        tracing::error!("leftovers: lake listing: {e}");
    }
}

#[derive(Clone)]
struct Api {
    pool: PgPool,
    catalog: Option<Arc<dyn Catalog>>,
    lake: Option<Arc<dyn TableCatalog>>,
}

/// `GET /quality/lake/leftovers` and `DELETE /quality/lake/leftovers/{bucket}`.
pub fn routes(
    pool: PgPool,
    catalog: Option<Arc<dyn Catalog>>,
    lake: Option<Arc<dyn TableCatalog>>,
) -> Router {
    Router::new()
        .route("/quality/lake/leftovers", get(listing))
        .route("/quality/lake/leftovers/{bucket}", delete(delete_leftovers))
        .with_state(Api {
            pool,
            catalog,
            lake,
        })
}

/// The routes' OpenAPI paths and schemas.
#[derive(Debug, OpenApi)]
#[openapi(
    paths(listing, delete_leftovers),
    components(schemas(BucketLeftovers, Leftovers, Leftover, LeftoversDeleted))
)]
pub struct LeftoversDoc;

/// A layers bucket's datasets and leftovers.
#[derive(Debug, Serialize, ToSchema)]
pub struct BucketLeftovers {
    pub bucket: String,
    /// The datasets living there.
    pub datasets: Vec<String>,
    pub leftovers: Vec<Leftover>,
    /// Its leftovers were deleted: gold's install leaves it out.
    pub retired: bool,
    /// Retired, its gold still to drop once an install done without it.
    pub gold_pending: bool,
}

/// Every layers bucket quality knows of.
#[derive(Debug, Serialize, ToSchema)]
pub struct Leftovers {
    pub buckets: Vec<BucketLeftovers>,
}

/// What a deletion dropped, and whether gold waits for an install.
#[derive(Debug, Serialize, ToSchema)]
pub struct LeftoversDeleted {
    /// `namespace.table`, each dropped.
    pub dropped: Vec<String>,
    /// Gold is dropped once an install done without the bucket (minutes).
    pub gold_pending: bool,
}

/// The buckets to look at: the last install's, the datasets', the
/// retired ones; never `qd-lake`.
async fn known_buckets(pool: &PgPool) -> Result<BTreeMap<String, (bool, bool)>, sqlx::Error> {
    let mut out: BTreeMap<String, (bool, bool)> = BTreeMap::new();
    for b in crate::gold_install::installed_layers(pool).await? {
        out.entry(b).or_default();
    }
    for b in crate::dataset_buckets::all(pool).await?.into_values() {
        out.entry(b).or_default();
    }
    let rows: Vec<(String, bool)> = sqlx::query_as(
        "SELECT bucket, namespace_dropped_at IS NULL FROM quality.retired_layers_buckets",
    )
    .fetch_all(pool)
    .await?;
    for (b, pending) in rows {
        out.insert(b, (true, pending));
    }
    out.retain(|b, _| may_hold_layers(b));
    Ok(out)
}

/// Whether the lake's error says the bucket is no longer a layers bucket
/// (the core's `not_a_layers_bucket`: unmarked).
fn unmarked(error: &str) -> bool {
    error.contains("not_a_layers_bucket")
}

/// Every layers bucket's datasets and leftovers; a retired bucket whose
/// gold is gone and that was unmarked since is not listed.
#[utoipa::path(get, path = "/quality/lake/leftovers", operation_id = "quality_lake_leftovers",
    tag = "cuts",
    responses((status = 200, description = "Each layers bucket", body = Leftovers),
        (status = 401), (status = 403, description = "Manages not every dataset"), (status = 503)))]
async fn listing(State(api): State<Api>, Extension(caller): Extension<Caller>) -> Response {
    if !caller.can_every(MANAGE, "dataset") {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    let (Some(catalog), Some(lake)) = (&api.catalog, &api.lake) else {
        return crate::refusal::no_catalog();
    };
    let known = match known_buckets(&api.pool).await {
        Ok(k) => k,
        Err(e) => {
            tracing::error!("leftovers: buckets: {e}");
            return refuse(StatusCode::SERVICE_UNAVAILABLE, "unavailable");
        }
    };
    let mut buckets = Vec::with_capacity(known.len());
    for (bucket, (retired, gold_pending)) in known {
        let o = match owners(&api.pool, catalog.as_ref(), &bucket).await {
            Ok(o) => o,
            Err(why) => return refuse(StatusCode::SERVICE_UNAVAILABLE, why),
        };
        let namespaces = match namespaces_of(lake.as_ref(), &bucket).await {
            Ok(n) => n,
            // Retired, its gold gone and the bucket unmarked since: no
            // longer a layers bucket, nothing of quality's left there.
            Err(e) if retired && !gold_pending && unmarked(&e) => continue,
            Err(e) => {
                tracing::warn!(bucket, "leftovers: lake: {e}");
                return refuse(StatusCode::SERVICE_UNAVAILABLE, "lake_unavailable");
            }
        };
        buckets.push(BucketLeftovers {
            leftovers: leftovers(&namespaces, &o),
            datasets: o.datasets.into_iter().collect(),
            bucket,
            retired,
            gold_pending,
        });
    }
    Json(Leftovers { buckets }).into_response()
}

/// Deletes a layers bucket's leftovers: its tables no dataset owns at
/// once, its gold once an install done without it (when no dataset lives
/// there).
#[utoipa::path(delete, path = "/quality/lake/leftovers/{bucket}", operation_id = "quality_delete_lake_leftovers",
    tag = "cuts", params(("bucket" = String, Path)), request_body = Confirm,
    responses((status = 200, description = "Deleted", body = LeftoversDeleted), (status = 401), (status = 403),
        (status = 404, description = "`not_found`: nothing left over there"),
        (status = 409, description = "`dataset_removing`: a dataset of the bucket is still being deleted (its gold); ask again in a moment"),
        (status = 422, description = "`confirm`: not the bucket; `not_layers`: not a bucket that may hold layers"),
        (status = 503)))]
async fn delete_leftovers(
    State(api): State<Api>,
    Extension(caller): Extension<Caller>,
    Path(bucket): Path<String>,
    Json(body): Json<Confirm>,
) -> Response {
    if !caller.can_every(MANAGE, "dataset") {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    if !may_hold_layers(&bucket) {
        return refuse(StatusCode::UNPROCESSABLE_ENTITY, "not_layers");
    }
    if body.confirm != bucket {
        return refuse(StatusCode::UNPROCESSABLE_ENTITY, "confirm");
    }
    let (Some(catalog), Some(lake)) = (&api.catalog, &api.lake) else {
        return crate::refusal::no_catalog();
    };
    let o = match owners(&api.pool, catalog.as_ref(), &bucket).await {
        Ok(o) => o,
        Err(why) => return refuse(StatusCode::SERVICE_UNAVAILABLE, why),
    };
    let namespaces = match namespaces_of(lake.as_ref(), &bucket).await {
        Ok(n) => n,
        Err(e) => {
            tracing::warn!(bucket, "leftovers: lake: {e}");
            return refuse(StatusCode::SERVICE_UNAVAILABLE, "lake_unavailable");
        }
    };
    let found = leftovers(&namespaces, &o);
    if found.is_empty() {
        // A dataset of the bucket still being deleted keeps its gold for a
        // moment: asked again once it is removed, its gold is a leftover.
        match removing(&api.pool, &o).await {
            Ok(true) => return refuse(StatusCode::CONFLICT, "dataset_removing"),
            Ok(false) => {}
            Err(e) => {
                tracing::error!("leftovers: deletions: {e}");
                return refuse(StatusCode::SERVICE_UNAVAILABLE, "unavailable");
            }
        }
        return refuse(StatusCode::NOT_FOUND, "not_found");
    }
    let mut dropped = Vec::new();
    let mut gold_pending = false;
    for l in &found {
        if l.namespace.eq_ignore_ascii_case(GOLD) {
            gold_pending = true;
            continue;
        }
        for t in &l.tables {
            if let Err(e) = lake.drop_table(&bucket, &l.namespace, t).await {
                tracing::error!(bucket, "leftovers: lake: {e}");
                return refuse(StatusCode::SERVICE_UNAVAILABLE, "lake_unavailable");
            }
            forget_listed(&api.pool, &bucket, &l.namespace, Some(t)).await;
            if let Some(d) = crate::setup_forgets::dataset_of_namespace(&l.namespace) {
                let key = crate::setup_forgets::dataset_key(d);
                crate::setup_forgets::ask_all(&api.pool, &[key]).await;
            }
            dropped.push(format!("{}.{t}", l.namespace));
        }
    }
    if gold_pending {
        let retired = sqlx::query(
            "INSERT INTO quality.retired_layers_buckets (bucket, retired_by) VALUES ($1, $2)
             ON CONFLICT (bucket) DO UPDATE
                SET retired_at = now(), retired_by = EXCLUDED.retired_by, gold_dropped_at = NULL,
                    namespace_dropped_at = NULL",
        )
        .bind(&bucket)
        .bind(caller.account.as_str())
        .execute(&api.pool)
        .await;
        if let Err(e) = retired {
            tracing::error!("leftovers: retiring the bucket: {e}");
            return refuse(StatusCode::SERVICE_UNAVAILABLE, "unavailable");
        }
    }
    tracing::info!(
        bucket,
        dropped = dropped.len(),
        gold_pending,
        "a layers bucket's leftovers deleted"
    );
    let entry = AuditEntry {
        action: MANAGE,
        resource: format!("lake/bucket/{bucket}"),
        change: Change::Deleted,
    };
    if let Err(e) = caller.audit(entry).await {
        tracing::error!("leftovers: audit: {e}");
        return refuse(StatusCode::SERVICE_UNAVAILABLE, "audit_unavailable");
    }
    Json(LeftoversDeleted {
        dropped,
        gold_pending,
    })
    .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ns(name: &str, tables: &[&str]) -> (String, Vec<String>) {
        (name.into(), tables.iter().map(|t| t.to_string()).collect())
    }

    fn owners(datasets: &[&str], unsure: bool) -> Owners {
        Owners {
            datasets: datasets.iter().map(|d| d.to_string()).collect(),
            unsure,
        }
    }

    #[test]
    fn a_bucket_with_no_dataset_leaves_everything_over_gold_too() {
        let all = [
            ns("quality_gold", &["findings", "run_summary"]),
            ns("ventas_bronze", &["t"]),
            ns("empty", &[]),
        ];
        let got = leftovers(&all, &owners(&[], false));
        let names: Vec<_> = got.iter().map(|l| l.namespace.as_str()).collect();
        assert_eq!(names, ["quality_gold", "ventas_bronze"]);
    }

    #[test]
    fn a_living_dataset_keeps_its_schemas_and_gold() {
        let all = [
            ns("quality_gold", &["findings"]),
            ns("Clientes_Bronze", &["t"]),
            ns("clientes_silver", &["t"]),
            ns("viejo_silver", &["t"]),
        ];
        let got = leftovers(&all, &owners(&["clientes"], false));
        assert_eq!(
            got,
            vec![Leftover {
                namespace: "viejo_silver".into(),
                tables: vec!["t".into()]
            }]
        );
    }

    #[test]
    fn a_mapping_not_read_keeps_gold() {
        let all = [ns("quality_gold", &["findings"]), ns("x_bronze", &["t"])];
        let got = leftovers(&all, &owners(&[], true));
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].namespace, "x_bronze");
    }
}

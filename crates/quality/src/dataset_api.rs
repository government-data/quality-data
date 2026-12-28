//! What the cuts and schedules screen reads (decisions 0035 and 0040), in
//! the module's `user_router`: the datasets the catalog's `main` has, and a
//! dataset's recent cuts with their state, their run, where they came from,
//! the records evaluated and their manifest. Behind `quality:ViewPipelines`
//! on `pipeline/<dataset>`, asked of the request's [`Caller`]; the rules
//! screen asks for the datasets by `quality:ViewRules` on
//! `catalog/<dataset>` (decision 0019).

use std::collections::HashMap;
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Extension, Json, Router};
use chrono::{DateTime, NaiveDate, Utc};
use contracts::Caller;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use utoipa::{OpenApi, ToSchema};
use uuid::Uuid;

use crate::catalog::Catalog;
use crate::mapping::Mapping;
use crate::refusal::{refuse, refuse_because};

pub const VIEW: &str = "quality:ViewPipelines";
/// What the rules screen asks a dataset for (decision 0019).
const VIEW_RULES: &str = "quality:ViewRules";
/// The most recent cuts a list shows.
const RECENT: i64 = 60;

#[derive(Clone)]
struct DatasetApi {
    pool: PgPool,
    catalog: Option<Arc<dyn Catalog>>,
}

/// `GET /quality/datasets` and `GET /quality/datasets/{dataset}/cuts`.
pub fn routes(pool: PgPool, catalog: Option<Arc<dyn Catalog>>) -> Router {
    Router::new()
        .route("/quality/datasets", get(datasets))
        .route("/quality/datasets/{dataset}/cuts", get(cuts))
        .with_state(DatasetApi { pool, catalog })
}

/// The routes' OpenAPI paths and schemas.
#[derive(Debug, OpenApi)]
#[openapi(
    paths(datasets, cuts),
    components(schemas(DatasetOut, DatasetFrom, FieldColumn, CutOut, CutWait))
)]
pub struct DatasetDoc;

/// A dataset of the catalog's `main`, and where its mapping reads it
/// (decision 0043, point 1): nothing of it if the mapping does not read.
#[derive(Debug, Serialize, ToSchema)]
pub struct DatasetOut {
    pub name: String,
    /// The source's table an extraction reads; none for a dataset loaded
    /// into the lake by hand.
    pub from: Option<DatasetFrom>,
    /// Its table in the lake's `<name>_bronze` namespace.
    pub bronze: Option<String>,
    /// Its silver table in `<name>_silver`; none when it is read from
    /// bronze (decision 0061, point 2).
    pub silver: Option<String>,
    /// The days before each cut its extraction reads (decision 0100); none
    /// when it reads the whole table.
    pub window_days: Option<u32>,
    /// The mapped date field its window is on, with `window_days`.
    pub window_field: Option<String>,
    /// How each cut loads it (decision 0109).
    pub load: DatasetLoad,
    /// Each field of the mapping and the column it reads.
    pub fields: Vec<FieldColumn>,
    /// Its latest cut's date (`YYYY-MM-DD`); none before its first run
    /// (decision 0049: _no cuts yet_).
    pub last_cut: Option<String>,
    /// The server its latest cut was read from (decision 0108, point 5).
    pub last_server: Option<String>,
}

/// How each cut loads a dataset (decision 0109): `snapshot` or `replace`,
/// the whole table or window; `incremental`, the days since the last load
/// less `overlap_days`; `upsert`, the rows changed since then less
/// `overlap_days`; `cdc`, the source's changes since then; the whole read
/// again on the first cut of each `reload` period (`weekly`, `monthly`).
#[derive(Debug, Serialize, ToSchema)]
pub struct DatasetLoad {
    pub strategy: String,
    pub overlap_days: Option<u32>,
    pub reload: Option<String>,
    /// An `upsert`'s version column (`rowversion`, an increasing integer).
    pub version: Option<String>,
    /// The field it advances by, as the mapping names it.
    pub field: Option<String>,
    /// An `incremental`'s corrections: `reversal` or `fingerprint`.
    pub corrections: Option<String>,
}

impl DatasetLoad {
    fn snapshot() -> Self {
        Self {
            strategy: "snapshot".into(),
            overlap_days: None,
            reload: None,
            version: None,
            field: None,
            corrections: None,
        }
    }
}

/// A source's table: the source by name, its schema if the mapping names
/// one, and the table.
#[derive(Debug, Serialize, ToSchema)]
pub struct DatasetFrom {
    pub source: String,
    /// The database a full name gives (`database.schema.table`, 0108).
    pub database: Option<String>,
    pub schema: Option<String>,
    pub table: String,
}

/// A field of a mapping and the column it reads.
#[derive(Debug, Serialize, ToSchema)]
pub struct FieldColumn {
    pub field: String,
    pub column: String,
    /// It is a date: an `upsert` may advance by it (decision 0109).
    pub date: bool,
}

impl DatasetOut {
    /// A dataset by its mapping's text; only its name if it does not read.
    fn read(name: String, yaml: &str) -> Self {
        let Ok(m) = Mapping::parse(yaml) else {
            return Self {
                name,
                from: None,
                bronze: None,
                silver: None,
                window_days: None,
                window_field: None,
                load: DatasetLoad::snapshot(),
                fields: Vec::new(),
                last_cut: None,
                last_server: None,
            };
        };
        let silver = crate::layers::silver(&m).map(|(_, table)| table);
        let window = m.from.as_ref().and_then(|f| f.value.window.as_ref());
        let (window_days, window_field) = (window.map(|w| w.days), window.map(|w| w.field.clone()));
        let load = {
            use crate::mapping::LoadStrategy;
            let l = m.from.as_ref().and_then(|f| f.value.load.as_ref());
            let strategy = match m.strategy() {
                LoadStrategy::Snapshot => "snapshot",
                LoadStrategy::Replace => "replace",
                LoadStrategy::Incremental => "incremental",
                LoadStrategy::Upsert => "upsert",
                LoadStrategy::Cdc => "cdc",
            };
            DatasetLoad {
                strategy: strategy.into(),
                overlap_days: l
                    .filter(|l| {
                        matches!(l.strategy, LoadStrategy::Incremental | LoadStrategy::Upsert)
                    })
                    .map(|l| l.overlap_days),
                reload: l.and_then(|l| l.reload.as_ref()).map(|r| {
                    match r.every {
                        crate::mapping::ReloadEvery::Weekly => "weekly",
                        crate::mapping::ReloadEvery::Monthly => "monthly",
                    }
                    .to_string()
                }),
                version: l.and_then(|l| l.version.clone()),
                field: l.and_then(|l| l.field.clone()),
                corrections: l
                    .filter(|l| l.strategy == LoadStrategy::Incremental)
                    .map(|l| match l.corrections {
                        crate::mapping::Corrections::Reversal => "reversal".to_string(),
                        crate::mapping::Corrections::Fingerprint => "fingerprint".to_string(),
                    }),
            }
        };
        let from = m.from.map(|f| {
            let (schema, table) = f.value.schema_and_table();
            DatasetFrom {
                source: f.value.source.clone(),
                database: f.value.database().map(str::to_string),
                schema: schema.map(str::to_string),
                table: table.to_string(),
            }
        });
        let fields = m
            .fields
            .into_iter()
            .map(|(field, f)| FieldColumn {
                field,
                date: f.value.kind == crate::mapping::Kind::Date,
                column: f.value.column,
            })
            .collect();
        Self {
            name,
            from,
            bronze: Some(m.source.value),
            silver,
            window_days,
            window_field,
            load,
            fields,
            last_cut: None,
            last_server: None,
        }
    }
}

/// A dataset's cut, as the screen shows it.
#[derive(Debug, Serialize, ToSchema, sqlx::FromRow)]
pub struct CutOut {
    #[schema(value_type = String)]
    pub id: Uuid,
    /// `YYYY-MM-DD`.
    pub cut: String,
    /// `extracting`, `evaluating`, `done` or `failed`.
    pub state: String,
    /// 1, and one more each time it was replaced.
    pub run: i32,
    /// Fired by a schedule; else asked by a person (_Run now_).
    pub scheduled: bool,
    #[schema(value_type = String, format = DateTime)]
    pub due_at: DateTime<Utc>,
    #[schema(value_type = String, format = DateTime)]
    pub fired_at: DateTime<Utc>,
    /// The records its evaluation read, once its current run evaluated
    /// (none while a replaced cut runs again: the earlier run's count is
    /// not this one's).
    pub records: Option<i64>,
    /// Its evaluation's manifest in the warehouse bucket, once evaluated.
    pub manifest: Option<String>,
    /// Failed: the step it failed at (`prepare`, `extract`, `derive` or
    /// `evaluate`) and its class: the core's refusal, its run's report, or
    /// what its job said (words that name no value).
    pub failed_at: Option<String>,
    pub error: Option<String>,
    /// Failed: the engine's message of the statement that failed, as its
    /// run reported it (Trino's words, on one line), when it gave one.
    pub detail: Option<String>,
    /// Failed as `reference_cut_missing|_running|_failed`: the dataset its
    /// rules read whose cut of the day was not ready.
    pub reference: Option<String>,
    /// The request that opened it, when a person asked for it (the
    /// platform's `X-Request-Id`, shown as its reference).
    pub request_id: Option<String>,
    /// What it waits for before its chain starts, while it waits (the same
    /// wait its notification names).
    #[sqlx(skip)]
    pub wait: Option<CutWait>,
    #[serde(skip)]
    #[schema(ignore)]
    wait_reason: Option<String>,
    #[serde(skip)]
    #[schema(ignore)]
    wait_subject: Option<String>,
    #[serde(skip)]
    #[schema(ignore)]
    wait_since: Option<DateTime<Utc>>,
    #[serde(skip)]
    #[schema(ignore)]
    wait_until: Option<DateTime<Utc>>,
}

/// What a cut waits for before its chain starts (decision 0109's cut
/// order, and the other "not yet" of a cut): a cut a person opened, or a
/// schedule's fire not answered yet (then the cut is listed as `waiting`).
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct CutWait {
    /// `waits_for_reference` (another dataset's cut of the day, `subject`),
    /// `waits_for_listing` (its source's listing, `subject` the catalog),
    /// `waits_for_gold` (gold's install; `subject` a bucket just marked),
    /// `waits_for_data_bucket`, `waits_for_file` or `lake_moving`.
    pub reason: String,
    pub subject: Option<String>,
    /// Since when it waits for this.
    #[schema(value_type = String, format = DateTime)]
    pub since: DateTime<Utc>,
    /// Until when it may wait: past it the cut goes on anyway. None for a
    /// wait noted before this was kept.
    #[schema(value_type = Option<String>, format = DateTime)]
    pub until: Option<DateTime<Utc>>,
}

impl CutOut {
    fn with_wait(mut self) -> Self {
        if let (Some(reason), Some(since)) = (self.wait_reason.take(), self.wait_since.take()) {
            self.wait = Some(CutWait {
                reason,
                subject: self.wait_subject.take(),
                since,
                until: self.wait_until.take(),
            });
        }
        self
    }
}

/// Which screen asks: `pipelines` (the default) or `rules`.
#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct DatasetsQuery {
    #[serde(rename = "for")]
    #[param(rename = "for")]
    pub for_: Option<String>,
}

/// The datasets whose pipeline the caller may see, by name; with
/// `for=rules`, those whose rules (`catalog/<dataset>`).
#[utoipa::path(get, path = "/quality/datasets", operation_id = "quality_list_datasets", tag = "cuts",
    params(DatasetsQuery),
    responses((status = 200, body = [DatasetOut]), (status = 401), (status = 403),
        (status = 422, description = "`for` is neither `pipelines` nor `rules`"),
        (status = 503, description = "No catalog to know them")))]
async fn datasets(
    State(api): State<DatasetApi>,
    Extension(caller): Extension<Caller>,
    Query(query): Query<DatasetsQuery>,
) -> Response {
    let (action, kind) = match query.for_.as_deref() {
        None | Some("pipelines") => (VIEW, "pipeline"),
        Some("rules") => (VIEW_RULES, "catalog"),
        Some(_) => return refuse(StatusCode::UNPROCESSABLE_ENTITY, "for"),
    };
    if !caller.can_some(action) {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    let Some(catalog) = &api.catalog else {
        return crate::refusal::no_catalog();
    };
    let last: Result<Vec<(String, String)>, sqlx::Error> =
        sqlx::query_as("SELECT dataset, max(cut)::text FROM quality.cuts GROUP BY dataset")
            .fetch_all(&api.pool)
            .await;
    let Ok(last) = last.map(|rows| rows.into_iter().collect::<HashMap<_, _>>()) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let servers: Result<Vec<(String, Option<String>)>, sqlx::Error> = sqlx::query_as(
        "SELECT DISTINCT ON (dataset) dataset, server FROM quality.cut_origins
          ORDER BY dataset, cut DESC, read_at DESC",
    )
    .fetch_all(&api.pool)
    .await;
    let Ok(servers) = servers.map(|rows| rows.into_iter().collect::<HashMap<_, _>>()) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    match catalog.mappings().await {
        Ok(mappings) => {
            let seen: Vec<DatasetOut> = mappings
                .into_iter()
                .filter(|m| caller.can(action, &format!("{kind}/{}", m.dataset)))
                .map(|m| DatasetOut {
                    last_cut: last.get(&m.dataset).cloned(),
                    last_server: servers.get(&m.dataset).cloned().flatten(),
                    ..DatasetOut::read(m.dataset, &m.yaml)
                })
                .collect();
            Json(seen).into_response()
        }
        Err(e) => {
            tracing::error!("datasets: catalog: {e}");
            let (code, cause) = ("catalog_unavailable", "catalog_unreachable");
            refuse_because(StatusCode::SERVICE_UNAVAILABLE, code, cause)
        }
    }
}

/// A dataset's most recent cuts, newest first.
#[utoipa::path(get, path = "/quality/datasets/{dataset}/cuts", operation_id = "quality_list_cuts", tag = "cuts",
    params(("dataset" = String, Path)),
    responses((status = 200, body = [CutOut]), (status = 401), (status = 403)))]
async fn cuts(
    State(api): State<DatasetApi>,
    Extension(caller): Extension<Caller>,
    Path(dataset): Path<String>,
) -> Response {
    if !caller.can(VIEW, &format!("pipeline/{dataset}")) {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    let rows = match waiting_fires(&api.pool, &dataset).await {
        Ok(mut waiting) => recent_cuts(&api.pool, &dataset, RECENT).await.map(|rows| {
            waiting.extend(rows);
            waiting
        }),
        Err(e) => Err(e),
    };
    match rows {
        Ok(rows) => Json(rows).into_response(),
        Err(e) => {
            tracing::error!("cuts: {e}");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

/// A noted wait: the day, reason, subject, since and until.
type WaitRow = (
    NaiveDate,
    String,
    Option<String>,
    DateTime<Utc>,
    Option<DateTime<Utc>>,
);

/// A schedule's fires of `dataset` not answered yet because the cut waits
/// (425: no cut of theirs opened since they began to wait), listed as
/// cuts in state `waiting` (nil id, due and fired when it began to wait).
/// Not while that day's cut is open: its own wait is the one noted (a wait
/// that changed subject starts again, after the cut fired).
async fn waiting_fires(pool: &PgPool, dataset: &str) -> Result<Vec<CutOut>, sqlx::Error> {
    let rows: Vec<WaitRow> = sqlx::query_as(
        "SELECT w.cut, w.reason, w.subject, w.since, w.until FROM quality.cut_waits w
              WHERE w.dataset = $1 AND w.noted_at > now() - make_interval(mins => $2)
                AND NOT EXISTS (SELECT 1 FROM quality.cuts c
                                 WHERE c.dataset = w.dataset AND c.cut = w.cut
                                   AND (c.fired_at >= w.since - interval '1 minute'
                                        OR c.state IN ('extracting', 'evaluating')))
              ORDER BY w.cut DESC",
    )
    .bind(dataset)
    .bind(crate::notices::read::WAIT_MINUTES)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(cut, reason, subject, since, until)| CutOut {
            id: Uuid::nil(),
            cut: cut.to_string(),
            state: "waiting".into(),
            run: 1,
            scheduled: true,
            due_at: since,
            fired_at: since,
            records: None,
            manifest: None,
            failed_at: None,
            error: None,
            detail: None,
            reference: None,
            request_id: None,
            wait: Some(CutWait {
                reason,
                subject,
                since,
                until,
            }),
            wait_reason: None,
            wait_subject: None,
            wait_since: None,
            wait_until: None,
        })
        .collect())
}

/// A dataset's `limit` most recent cuts, newest first, each failed one with
/// its stage and why, each opened one still waiting with what for.
pub(crate) async fn recent_cuts(
    pool: &PgPool,
    dataset: &str,
    limit: i64,
) -> Result<Vec<CutOut>, sqlx::Error> {
    sqlx::query_as(
        "SELECT c.id, c.cut::text AS cut, c.state, c.run, c.schedule_id IS NOT NULL AS scheduled,
                c.due_at, c.fired_at, s.records, s.manifest,
                CASE WHEN c.state = 'failed' THEN COALESCE(c.failed_step,
                     CASE WHEN e.state = 'failed' THEN 'extract' ELSE 'evaluate' END) END AS failed_at,
                CASE WHEN c.state = 'failed' THEN COALESCE(c.failed_class, v.error, e.error) END
                    AS error,
                m.detail, rf.reference, c.request_id, w.reason AS wait_reason,
                w.subject AS wait_subject, w.since AS wait_since, w.until AS wait_until
           FROM quality.cuts c
           LEFT JOIN quality.cut_waits w
             ON w.dataset = c.dataset AND w.cut = c.cut AND c.state = 'extracting'
            AND w.noted_at > now() - make_interval(mins => $3)
            AND (c.schedule_id IS NULL
                 AND NOT EXISTS (SELECT 1 FROM quality.chain_starts cs
                                  WHERE cs.job = c.extract_job))
           LEFT JOIN quality.reference_refusals rf
             ON rf.dataset = c.dataset AND rf.cut = c.cut AND c.state = 'failed'
            AND rf.class = c.failed_class
           LEFT JOIN LATERAL (
                SELECT st->>'message' AS detail
                  FROM quality.job_bundles b
                  JOIN quality.job_reports r ON r.run = b.run,
                       jsonb_array_elements(r.report->'statements') st
                 WHERE c.state = 'failed' AND b.dataset = c.dataset AND b.cut = c.cut
                   AND r.state = 'failed' AND r.received_at >= c.fired_at
                   AND st->>'state' = 'failed' AND st ? 'message'
                 ORDER BY r.received_at DESC
                 LIMIT 1) m ON true
           LEFT JOIN quality.run_summary s
             ON s.dataset = c.dataset AND s.cut = c.cut AND s.reported_at >= c.fired_at
           LEFT JOIN quality.jobs e ON e.id = c.extract_job
           LEFT JOIN quality.jobs v ON v.id = c.evaluate_job
          WHERE c.dataset = $1
          ORDER BY c.cut DESC
          LIMIT $2",
    )
    .bind(dataset)
    .bind(limit)
    .bind(crate::notices::read::WAIT_MINUTES)
    .fetch_all(pool)
    .await
    .map(|rows: Vec<CutOut>| rows.into_iter().map(CutOut::with_wait).collect())
}

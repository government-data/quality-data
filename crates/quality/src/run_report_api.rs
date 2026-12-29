//! A run's report from its job runner (decision 0090, rulings 75 and 76):
//! `POST /internal/quality/v1/runs/{run}/report` with the bundle route's
//! machine token. The core checks the digest against the run's pinned
//! bundle and takes rows only for statements the bundle declares as a
//! `Rows` read, within their columns and row count: counts and names,
//! never values. It keeps the report once, and on an evaluate's (or a
//! backfill's) `done` writes the index from the run's read-back rows and
//! marks the cut done.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{header::AUTHORIZATION, HeaderMap, StatusCode};
use axum::routing::post;
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::PgPool;

use crate::bundle::{self, Bundle, BundleSigner, Expect};
use crate::machine_tokens::MachineTokens;

/// The statements whose rows feed the index (quality-jobs' evaluate).
const INDEX_SUMMARY: &str = "index_run_summary";
/// The statement whose rows are a `tables` run's listing.
const LISTING: &str = "listing";
/// The statement of a source's own listing that names the databases its
/// login may read (`quality-jobs`' `tables::DATABASES`, decision 0108).
const DATABASES: &str = "databases";

/// What a job runner reports of a run.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RunReport {
    pub digest: String,
    pub state: RunState,
    pub statements: Vec<StatementReport>,
    #[serde(default)]
    pub snapshots: Vec<SnapshotFilled>,
    #[serde(default)]
    pub error_class: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RunState {
    Done,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StatementState {
    Done,
    Skipped,
    Failed,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StatementReport {
    pub id: String,
    pub state: StatementState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rows: Option<Vec<Vec<Value>>>,
    /// A failed statement's message from the engine (Trino's, on one
    /// line; the user's ruling of 2026-12-07): shown with the cut that
    /// failed, for whoever runs the ETL. Kept to [`MESSAGE_CHARS`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// The longest engine message kept of a failed statement.
pub const MESSAGE_CHARS: usize = 1000;

/// Every statement's message on one line, at most [`MESSAGE_CHARS`].
fn trim_messages(r: &mut RunReport) {
    for st in &mut r.statements {
        st.message = st.message.as_deref().and_then(kept);
    }
}

/// `message` on one line, at most [`MESSAGE_CHARS`] characters.
fn kept(message: &str) -> Option<String> {
    let joined = message.split_whitespace().collect::<Vec<_>>().join(" ");
    if joined.is_empty() {
        return None;
    }
    Some(if joined.chars().count() > MESSAGE_CHARS {
        let mut cut: String = joined.chars().take(MESSAGE_CHARS - 1).collect();
        cut.push('…');
        cut
    } else {
        joined
    })
}

/// A placeholder as the runner filled it: a snapshot id or a bigint.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotFilled {
    pub placeholder: String,
    pub value: String,
}

/// What the route uses besides the database.
#[derive(Clone)]
pub struct RunReportServices {
    /// Machine tokens for the bundle route's audience.
    pub tokens: Arc<dyn MachineTokens>,
    pub signer: Arc<dyn BundleSigner>,
    /// The catalog's `main`, whose mappings a schedule's fire fingerprints
    /// (ruling 92(c)).
    pub catalog: Option<Arc<dyn crate::catalog::Catalog>>,
    /// The sources' key, which seals a lookup's document until its job
    /// runner reads it (ruling 102).
    pub sealer: Option<Arc<dyn crate::source_store::Sealer>>,
    /// Where a lookup's document given to a job runner is recorded first,
    /// as a source's secrets are (ruling 102, decision 0030).
    pub log: Option<Arc<dyn crate::job_sources::IssueLog>>,
    /// Who links people to owners when an evaluate gives the owners'
    /// directory (decision 0098); without it the directory is kept only.
    pub links: Option<Arc<crate::owner_links::Linker>>,
    /// The loads' watch (decision 0115): each extract done judged; without
    /// it, with the defaults and no bell.
    pub watch: Option<Arc<crate::load_watch::Watch>>,
}

impl std::fmt::Debug for RunReportServices {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RunReportServices").finish_non_exhaustive()
    }
}

#[derive(Clone)]
struct Api {
    pool: PgPool,
    services: RunReportServices,
}

/// `POST /internal/quality/v1/runs/{run}/report`, and the values reads'
/// `POST …/runs/{run}/rows` ([`crate::run_rows_api`]), and the schedules
/// the orchestrator fires ([`crate::schedules_api`]).
pub fn routes(pool: PgPool, services: RunReportServices) -> Router {
    Router::new()
        .route("/internal/quality/v1/runs/{run}/report", post(report))
        .with_state(Api {
            pool: pool.clone(),
            services: services.clone(),
        })
        .merge(crate::run_rows_api::routes(pool.clone(), services.clone()))
        .merge(crate::schedules_api::routes(pool.clone(), services.clone()))
        .merge(crate::entity_lookup_api::internal_routes(pool, services))
}

type Refusal = (StatusCode, Json<Value>);

/// A pinned bundle's row: kind, dataset, cut, digest, the signed bundle
/// and the source a source's job reads.
type PinnedRow = (
    String,
    Option<String>,
    Option<chrono::NaiveDate>,
    String,
    String,
    Option<String>,
);

fn refused(status: StatusCode, error: &str) -> Refusal {
    (status, Json(json!({ "error": error })))
}

fn internal(e: impl std::fmt::Display) -> Refusal {
    tracing::error!("run report: {e}");
    refused(StatusCode::INTERNAL_SERVER_ERROR, "internal")
}

/// Whether `v` is a value of the Trino type `ty` (or null).
pub(crate) fn takes(ty: &str, v: &Value) -> bool {
    use crate::index_rows::ColumnType as T;
    let t = match ty {
        "bigint" => T::Bigint,
        "double" => T::Double,
        "boolean" => T::Boolean,
        "date" => T::Date,
        "array(bigint)" => T::BigintArray,
        _ => T::Varchar,
    };
    t.takes(v)
}

/// Whether `rows` fit what the bundle declared of `id`.
fn rows_fit(b: &Bundle, id: &str, rows: &[Vec<Value>]) -> bool {
    let Some(s) = b.statements.iter().find(|s| s.id == id) else {
        return false;
    };
    match &s.expects {
        Expect::Rows { columns, max_rows } => {
            u64::try_from(rows.len()).is_ok_and(|n| n <= *max_rows)
                && rows.iter().all(|r| {
                    r.len() == columns.len()
                        && r.iter().zip(columns).all(|(v, (_, ty))| takes(ty, v))
                })
        }
        _ => false,
    }
}

/// What follows an indexed cut: the campaigns' e-mails and the dataset's
/// dashboard row. Failures are logged; the report stands.
async fn after_cut(api: &Api, run: &str, dataset: &str, cut: chrono::NaiveDate) {
    // A campaign notifying after each cut (decision 0098): its e-mail
    // is queued once per cut, whatever happens to it later.
    let queued = crate::campaigns::notify::queue_cut(&api.pool, dataset, cut, chrono::Utc::now());
    if let Err(e) = queued.await {
        tracing::warn!(run, "campaigns after a cut: {e}");
    }
    // The dataset's own dashboard in gold (decision 0111, point 5).
    if let Some(catalog) = api.services.catalog.as_deref() {
        let written = crate::map_form::dashboard::after_evaluate(&api.pool, catalog, dataset);
        if let Err(e) = written.await {
            tracing::warn!(run, "dataset dashboard after a cut: {e}");
        }
    }
}

async fn report(
    State(api): State<Api>,
    Path(run): Path<String>,
    headers: HeaderMap,
    Json(mut r): Json<RunReport>,
) -> Result<StatusCode, Refusal> {
    trim_messages(&mut r);
    let caller = headers
        .get(AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.strip_prefix("Bearer "))
        .and_then(|t| api.services.tokens.client(t))
        .ok_or_else(|| refused(StatusCode::UNAUTHORIZED, "unauthorized"))?;
    let pinned: Option<PinnedRow> = sqlx::query_as(
        "SELECT kind, dataset, cut, digest, bundle, source FROM quality.job_bundles WHERE run = $1",
    )
    .bind(&run)
    .fetch_optional(&api.pool)
    .await
    .map_err(internal)?;
    let (kind, dataset, cut, digest, token, source) =
        pinned.ok_or_else(|| refused(StatusCode::NOT_FOUND, "no_bundle"))?;
    if r.digest != digest {
        return Err(refused(StatusCode::CONFLICT, "digest_mismatch"));
    }
    let b = bundle::verify(api.services.signer.as_ref(), &token, &run, &digest)
        .map_err(|_| internal("the pinned bundle does not verify"))?;
    for s in &r.statements {
        if let Some(rows) = &s.rows {
            if !rows_fit(&b, &s.id, rows) {
                return Err(refused(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "rows_not_allowed",
                ));
            }
        }
    }
    let state = match r.state {
        RunState::Done => "done",
        RunState::Failed => "failed",
    };
    let mut tx = api.pool.begin().await.map_err(internal)?;
    let kept = sqlx::query(
        "INSERT INTO quality.job_reports (run, state, error_class, report, reported_by)
         VALUES ($1, $2, $3, $4, $5) ON CONFLICT DO NOTHING",
    )
    .bind(&run)
    .bind(state)
    .bind(&r.error_class)
    .bind(sqlx::types::Json(&r))
    .bind(caller.worker_prefix())
    .execute(&mut *tx)
    .await
    .map_err(internal)?
    .rows_affected();
    if kept == 0 {
        return Err(refused(StatusCode::CONFLICT, "already_reported"));
    }
    if kind == crate::console_api::KIND && r.state == RunState::Failed {
        crate::console_run::failed(&api.pool, &run, r.error_class.as_deref()).await?;
    }
    if kind == "tables" && r.state == RunState::Done {
        listed(&mut tx, &run, source.as_deref(), &r).await?;
    }
    if kind == "tables" && only_engine_failed(&r) {
        engine_unread(&mut tx, &run, source.as_deref(), &r).await?;
    }
    if let (crate::bundle::FINGERPRINT, RunState::Done, Some(dataset), Some(cut)) =
        (kind.as_str(), r.state, dataset.as_deref(), cut)
    {
        let job = uuid::Uuid::parse_str(&run)
            .map_err(|_| refused(StatusCode::BAD_REQUEST, "invalid_run"))?;
        // Its days (`corrections: fingerprint`) or a `cdc` source's
        // version (decision 0109).
        if let Some(rows) = rows_of(&r, crate::load_keyed::SOURCE_VERSION) {
            let v = crate::load_keyed::source_version_from_rows(rows).ok_or_else(|| {
                refused(StatusCode::UNPROCESSABLE_ENTITY, "source_version_invalid")
            })?;
            crate::load_keyed::store_source_version(&mut tx, job, (dataset, cut), v)
                .await
                .map_err(internal)?;
        } else {
            let rows = rows_of(&r, crate::load_window::FINGERPRINTS)
                .ok_or_else(|| refused(StatusCode::UNPROCESSABLE_ENTITY, "fingerprints_missing"))?;
            let days = crate::load_window::fingerprints_from_rows(rows)
                .ok_or_else(|| refused(StatusCode::UNPROCESSABLE_ENTITY, "fingerprints_invalid"))?;
            crate::load_window::store_fingerprints(&mut tx, job, dataset, cut, &days)
                .await
                .map_err(internal)?;
        }
    }
    if kind == crate::campaigns::progress::JOB_KIND && r.state == RunState::Done {
        progress(&mut tx, &run, (dataset.as_deref(), cut), &r).await?;
    }
    let indexed = matches!(kind.as_str(), "evaluate" | "backfill") && r.state == RunState::Done;
    if let (true, Some(dataset), Some(cut)) = (indexed, dataset.as_deref(), cut) {
        index(&mut tx, &run, dataset, cut, &b, &r).await?;
    }
    tx.commit().await.map_err(internal)?;
    if let (true, Some(dataset), Some(cut)) = (indexed, dataset.as_deref(), cut) {
        after_cut(&api, &run, dataset, cut).await;
    }
    reported(&api, &run, (&kind, dataset.as_deref(), cut), &r).await;
    Ok(StatusCode::NO_CONTENT)
}

/// After a report is kept: counted, logged, and an extract's load judged
/// by the loads' watch (decision 0115).
async fn reported(
    api: &Api,
    run: &str,
    (kind, dataset, cut): (&str, Option<&str>, Option<chrono::NaiveDate>),
    r: &RunReport,
) {
    crate::health_metrics::run_finished(kind, r.state == RunState::Done);
    logged(run, kind, (dataset, cut), r);
    if let ("extract", RunState::Done, Some(dataset), Some(cut)) = (kind, r.state, dataset, cut) {
        let watch = api.services.watch.clone().unwrap_or_default();
        crate::load_watch::extract_done(&api.pool, &watch, (run, dataset, cut), r).await;
    }
}

/// What ran, on which dataset and cut, and how it ended (sdk decision
/// 0027, point 4): a failure is a warning naming its class and the first
/// statement that failed; its chain's end says whether the cut failed.
fn logged(
    run: &str,
    kind: &str,
    (dataset, cut): (Option<&str>, Option<chrono::NaiveDate>),
    r: &RunReport,
) {
    let dataset = dataset.unwrap_or("-");
    let cut = cut.map(|c| c.to_string()).unwrap_or_default();
    match r.state {
        RunState::Done => tracing::info!(run, kind, dataset, cut, "run done"),
        RunState::Failed => {
            let failed = r
                .statements
                .iter()
                .find(|s| s.state == StatementState::Failed);
            let statement = failed.map_or("-", |s| s.id.as_str());
            // Not `message`: tracing's own field, the line's text.
            let cause = failed.and_then(|s| s.message.as_deref()).unwrap_or("");
            let error = r.error_class.as_deref().unwrap_or("-");
            tracing::warn!(
                run,
                kind,
                dataset,
                cut,
                error,
                statement,
                cause,
                "run failed"
            );
        }
    }
}

/// A `campaign_progress` run's read-back rows: the campaigns' numbers at
/// a cut already evaluated (decision 0098, point 8).
async fn progress(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    run: &str,
    at: (Option<&str>, Option<chrono::NaiveDate>),
    r: &RunReport,
) -> Result<(), Refusal> {
    let (Some(dataset), Some(cut)) = at else {
        return Ok(());
    };
    let rows = rows_of(r, crate::campaigns::progress::PROGRESS_READ);
    crate::campaigns::progress::take(tx, dataset, cut, run, rows.map_or(&[][..], Vec::as_slice))
        .await
        .map(|_| ())
        .map_err(internal)
}

fn rows_of<'a>(r: &'a RunReport, id: &str) -> Option<&'a Vec<Vec<Value>>> {
    r.statements
        .iter()
        .find(|s| s.id == id && s.state == StatementState::Done)
        .and_then(|s| s.rows.as_ref())
}

/// Which engine it reaches is asked best effort: a listing whose `engine`
/// statement alone failed is kept, its identity left unknown (and no longer
/// asked until the source is saved again).
async fn engine_unread(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    run: &str,
    source: Option<&str>,
    r: &RunReport,
) -> Result<(), Refusal> {
    let Some((owner, driver)) = listed(tx, run, source, r).await? else {
        return Ok(());
    };
    let class = r.error_class.as_deref().unwrap_or("unknown");
    crate::source_engine_store::unread(tx, &owner, class)
        .await
        .map_err(internal)?;
    tracing::warn!(
        run,
        source = owner,
        driver,
        error = class,
        "the engine's identity could not be read: the listing is kept, \
         the identity left unknown until the source is saved again"
    );
    Ok(())
}

/// Whether a failed run failed at its `engine` statement only, every other
/// one done: a `tables` run whose listing holds (best effort,
/// [`crate::source_engine`]).
fn only_engine_failed(r: &RunReport) -> bool {
    r.state == RunState::Failed
        && r.statements.iter().all(|s| {
            (s.id == crate::source_engine::STATEMENT && s.state == StatementState::Failed)
                || (s.id != crate::source_engine::STATEMENT && s.state == StatementState::Done)
        })
        && r.statements
            .iter()
            .any(|s| s.id == crate::source_engine::STATEMENT)
        && rows_of(r, LISTING).is_some()
}

/// A `tables` run's listing into `quality.source_tables` (ruling 68); the
/// source it is of and its driver, when it still exists and it is its own
/// listing (not another database's of its server).
async fn listed(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    run: &str,
    source: Option<&str>,
    r: &RunReport,
) -> Result<Option<(String, String)>, Refusal> {
    let job =
        uuid::Uuid::parse_str(run).map_err(|_| refused(StatusCode::BAD_REQUEST, "invalid_run"))?;
    let source = source.ok_or_else(|| refused(StatusCode::UNPROCESSABLE_ENTITY, "no_source"))?;
    let rows = rows_of(r, LISTING)
        .ok_or_else(|| refused(StatusCode::UNPROCESSABLE_ENTITY, "listing_missing"))?;
    let listing = crate::source_tables::listing_from_rows(source, rows);
    // The job's source is a catalog's key (decision 0108): the source's own
    // database, or another database of its server.
    let target: Option<(String, String, bool)> = sqlx::query_as(
        "SELECT s.name, s.driver, true FROM quality.sources s WHERE s.name = $1
         UNION ALL
         SELECT s.name, s.driver, false FROM quality.source_catalogs c
           JOIN quality.sources s ON s.name = c.source WHERE c.key = $1
         LIMIT 1",
    )
    .bind(source)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)?;
    let Some((owner, driver, own)) = target else {
        return Ok(None);
    };
    if !listing.is_valid(&driver) {
        return Err(refused(StatusCode::UNPROCESSABLE_ENTITY, "listing_invalid"));
    }
    crate::source_tables::store_run(tx, job, &listing, own)
        .await
        .map_err(internal)?;
    // The databases its login may read, found with the source's own listing.
    if let Some(found) = rows_of(r, DATABASES) {
        let mut names: Vec<String> = found
            .iter()
            .filter_map(|row| row.first().and_then(Value::as_str).map(str::to_string))
            .collect();
        names.sort_by_key(|n| n.to_lowercase());
        crate::source_tables::store_databases(tx, &owner, &names)
            .await
            .map_err(internal)?;
    }
    // Which engine its own catalog reaches, asked with its own listing.
    if own {
        if let Some(row) = rows_of(r, crate::source_engine::STATEMENT).and_then(|r| r.first()) {
            crate::source_engine_store::store(tx, &owner, row)
                .await
                .map_err(internal)?;
        }
    }
    Ok(own.then_some((owner, driver)))
}

/// The index from the run's read-back rows (ruling 76): its summary and
/// its rules' counts replace the cut's, and the cut is done.
async fn index(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    run: &str,
    dataset: &str,
    cut: chrono::NaiveDate,
    b: &Bundle,
    r: &RunReport,
) -> Result<(), Refusal> {
    let job =
        uuid::Uuid::parse_str(run).map_err(|_| refused(StatusCode::BAD_REQUEST, "invalid_run"))?;
    let summary = rows_of(r, INDEX_SUMMARY)
        .and_then(|rows| rows.first())
        .ok_or_else(|| refused(StatusCode::UNPROCESSABLE_ENTITY, "index_rows_missing"))?;
    let int = |v: &Value| v.as_i64().unwrap_or(0).max(0);
    let commit = b.catalog_commit.clone().unwrap_or_default();
    sqlx::query("DELETE FROM quality.run_summary WHERE dataset = $1 AND cut = $2")
        .bind(dataset)
        .bind(cut)
        .execute(&mut **tx)
        .await
        .map_err(internal)?;
    sqlx::query(
        "INSERT INTO quality.run_summary (dataset, cut, job_id, records, duration_ms, rules_commit)
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(dataset)
    .bind(cut)
    .bind(job)
    .bind(int(&summary[0]))
    .bind(int(&summary[1]))
    .bind(&commit)
    .execute(&mut **tx)
    .await
    .map_err(internal)?;
    for table in crate::index_rows::INDEX_TABLES {
        let rows = rows_of(r, &table.statement()).map_or(&[][..], Vec::as_slice);
        crate::index_rows::write(tx, table, dataset, cut, rows)
            .await
            .map_err(internal)?;
    }
    let progress = rows_of(r, crate::campaigns::progress::PROGRESS_READ);
    crate::campaigns::progress::take(
        tx,
        dataset,
        cut,
        run,
        progress.map_or(&[][..], Vec::as_slice),
    )
    .await
    .map_err(internal)?;
    sqlx::query("UPDATE quality.cuts SET state = 'done' WHERE dataset = $1 AND cut = $2")
        .bind(dataset)
        .bind(cut)
        .execute(&mut **tx)
        .await
        .map_err(internal)?;
    Ok(())
}

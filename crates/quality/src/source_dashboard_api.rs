//! A source's quality dashboard's routes (decision 0116):
//!
//! | Route | Does |
//! |---|---|
//! | `GET /quality/sources/{source}/dashboard` | the tables checked of those mapped, the dashboard's state, and whether the caller may change it |
//! | `PUT /quality/sources/{source}/dashboard` | `{shown}`: every mapped table checked, or none (the source's document's `dashboard:` line on `main`) |
//! | `GET /quality/datasets/{dataset}/source-dashboard` | whether the table is checked, its place in its source's dashboard, whether the caller may change it |
//! | `PUT /quality/datasets/{dataset}/source-dashboard` | `{shown}`: the table checked or unchecked (the first checked makes the dashboard, the last unchecked removes it) |
//! | `GET /quality/source-dashboards` | the sources with a table checked the caller may see, each one's state and the checked datasets its dashboard shows whose results the caller may view (the tables' «Tablero» item) |
//! | `GET /internal/quality/v1/source-dashboards` | the sources with a table checked and those datasets ([`crate::source_dashboard::Document`]), for the analytics module's machine client |
//! | `PUT /internal/quality/v1/source-dashboards/state` | the analytics module's word after each pass: the dashboards it holds and their datasets, or why its pass failed ([`sd::Report`]) |
//!
//! Reading a source's asks `quality:ViewSources` on the source; a table's,
//! that or `quality:ViewPipelines` / `quality:ViewResults` on its dataset;
//! writing either `quality:ManageSources` on the source, audited `changed`
//! on `source/<s>`. The list
//! names a source to whoever may view it or may view the results of one
//! of its datasets (`quality:ViewResults` on `pipeline/<d>`: who BI lets
//! open its dashboard). The internal routes take a machine token of a
//! module that requires `quality-results` ([`crate::results_callers`]),
//! as `dataset-catalogs`. BI's word is kept in memory ([`Reports`]):
//! after a restart a dashboard reads `creating` until BI's next pass.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::Instant;

use axum::extract::{Path, State};
use axum::http::{header::AUTHORIZATION, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, put};
use axum::{Extension, Json, Router};
use contracts::{AuditEntry, Caller, Change};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgPool;
use utoipa::{OpenApi, ToSchema};

use crate::catalog::Catalog;
use crate::files_api::{refuse, unavailable};
use crate::load_watch::SourceDocuments;
use crate::machine_tokens::MachineTokens;
use crate::source_api::{MANAGE, VIEW};
use crate::source_dashboard::{self as sd, Document, Report, State as DashState};

/// The internal route.
pub const PATH: &str = "/internal/quality/v1/source-dashboards";
/// The analytics module's word after each pass.
pub const STATE_PATH: &str = "/internal/quality/v1/source-dashboards/state";
/// Who BI lets open a source's dashboard: whoever reads one of its datasets' results.
pub const VIEW_RESULTS: &str = "quality:ViewResults";

/// BI's last word ([`sd::Report`]) and when it came, shared by the people's
/// and the internal routes.
#[derive(Debug, Clone, Default)]
pub struct Reports(Arc<RwLock<Option<(Report, Instant)>>>);

impl Reports {
    /// The process's own, for both routers.
    pub fn global() -> Self {
        static R: OnceLock<Reports> = OnceLock::new();
        R.get_or_init(Reports::default).clone()
    }

    /// Keeps `report` as BI's last word.
    pub fn put(&self, report: Report) {
        if let Ok(mut kept) = self.0.write() {
            *kept = Some((report, Instant::now()));
        }
    }

    /// BI's last word and its age in seconds.
    pub fn last(&self) -> Option<(Report, u64)> {
        self.0.read().ok().and_then(|k| {
            k.as_ref()
                .map(|(r, at)| (r.clone(), at.elapsed().as_secs()))
        })
    }
}

/// The check, as the source's page reads it.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct SourceDashboardView {
    pub source: String,
    /// A table is checked: the analytics module keeps «Calidad · <fuente>».
    pub shown: bool,
    /// The tables checked (datasets mapped from the source), which it shows.
    pub chosen: Vec<String>,
    /// Its title.
    pub title: String,
    /// The caller may change it.
    pub manages: bool,
    /// Where it stands: off, no dataset mapped, being made, ready, failed or being removed.
    pub state: DashState,
    /// The datasets mapped from the source, checked or not.
    pub datasets: Vec<String>,
}

/// A table's check, as its page reads it.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct DatasetDashboardView {
    pub dataset: String,
    /// The source it is mapped from.
    pub source: String,
    /// Its source's dashboard's title.
    pub title: String,
    /// The table is checked: its source's dashboard shows it.
    pub shown: bool,
    /// Its place in the dashboard: off, being put in, shown (ready), failed or being taken out.
    pub state: DashState,
    /// The source's dashboard's own state.
    pub source_state: DashState,
    /// The other tables of the source checked.
    pub others: u32,
    /// The caller may change it (`quality:ManageSources` on the source).
    pub manages: bool,
    /// The caller may open it on this table (`quality:ViewResults` on the dataset).
    pub views: bool,
}

/// One source's dashboard in the list.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct SourceDashboardItem {
    pub source: String,
    pub state: DashState,
    /// The datasets of it whose results the caller may view.
    pub datasets: Vec<String>,
}

/// The sources with their dashboard on that the caller may see.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct SourceDashboardList {
    pub sources: Vec<SourceDashboardItem>,
}

/// The check to write.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct SourceDashboardBody {
    pub shown: bool,
}

/// `main`'s commit after it was written.
#[derive(Debug, Serialize, ToSchema)]
pub struct SourceDashboardSaved {
    pub commit: String,
}

/// The routes' OpenAPI paths and schemas.
#[derive(Debug, OpenApi)]
#[openapi(
    paths(view, save, table_view, table_save, list),
    components(schemas(
        SourceDashboardView,
        DatasetDashboardView,
        SourceDashboardBody,
        SourceDashboardSaved,
        SourceDashboardItem,
        SourceDashboardList,
        DashState
    ))
)]
pub struct SourceDashboardDoc;

#[derive(Clone)]
struct Api {
    pool: PgPool,
    documents: Option<Arc<dyn SourceDocuments>>,
    catalog: Option<Arc<dyn Catalog>>,
    reports: Reports,
}

/// The people's routes.
pub fn routes(
    pool: PgPool,
    documents: Option<Arc<dyn SourceDocuments>>,
    catalog: Option<Arc<dyn Catalog>>,
    reports: Reports,
) -> Router {
    Router::new()
        .route("/quality/sources/{source}/dashboard", get(view).put(save))
        .route(
            "/quality/datasets/{dataset}/source-dashboard",
            get(table_view).put(table_save),
        )
        .route("/quality/source-dashboards", get(list))
        .with_state(Api {
            pool,
            documents,
            catalog,
            reports,
        })
}

/// The datasets mapped from each source, as `main` has the mappings; none
/// without a catalog.
async fn mapped(
    catalog: Option<&Arc<dyn Catalog>>,
) -> Result<BTreeMap<String, Vec<String>>, String> {
    let Some(catalog) = catalog else {
        return Ok(BTreeMap::new());
    };
    let mut by = BTreeMap::new();
    for m in catalog.mappings().await? {
        let Ok(parsed) = crate::mapping::Mapping::parse(&m.yaml) else {
            continue;
        };
        if let Some(from) = &parsed.from {
            by.insert(m.dataset.clone(), from.value.source.clone());
        }
    }
    Ok(sd::by_source(&by))
}

fn resource(source: &str) -> String {
    format!("source/{source}")
}

async fn exists(pool: &PgPool, source: &str) -> Result<bool, sqlx::Error> {
    crate::source_store::exists(pool, source).await
}

/// Whether a source's quality dashboard is on.
#[utoipa::path(get, path = "/quality/sources/{source}/dashboard", operation_id = "quality_source_dashboard",
    tag = "sources", params(("source" = String, Path)),
    responses((status = 200, body = SourceDashboardView), (status = 403), (status = 404), (status = 503)))]
async fn view(
    State(api): State<Api>,
    Extension(caller): Extension<Caller>,
    Path(source): Path<String>,
) -> Response {
    if !caller.can(VIEW, &resource(&source)) {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    match exists(&api.pool, &source).await {
        Ok(true) => {}
        Ok(false) => return refuse(StatusCode::NOT_FOUND, "not_found"),
        Err(e) => return unavailable("source dashboard", &e),
    }
    let Some(docs) = &api.documents else {
        return refuse(StatusCode::SERVICE_UNAVAILABLE, "catalog_not_configured");
    };
    let doc = match docs.read(&source).await {
        Ok(d) => d,
        Err(e) => {
            tracing::warn!(source, cause = %e, "source dashboard: the catalog did not answer");
            return refuse(
                StatusCode::SERVICE_UNAVAILABLE,
                crate::refusal::catalog_code(&e),
            );
        }
    };
    let datasets = match mapped(api.catalog.as_ref()).await {
        Ok(mut by) => by.remove(&source).unwrap_or_default(),
        Err(e) => {
            tracing::warn!(source, cause = %e, "source dashboard: the mappings were not read");
            return refuse(StatusCode::SERVICE_UNAVAILABLE, "catalog_unreachable");
        }
    };
    let checked = sd::chosen(doc.as_deref());
    let chosen = sd::kept(&checked, &datasets);
    let last = api.reports.last();
    Json(SourceDashboardView {
        shown: !chosen.is_empty(),
        title: sd::title(&source),
        manages: caller.can(MANAGE, &resource(&source)),
        state: sd::state(
            &source,
            !checked.is_empty(),
            !chosen.is_empty(),
            last.as_ref().map(|(r, a)| (r, *a)),
        ),
        chosen: chosen.into_iter().collect(),
        datasets,
        source,
    })
    .into_response()
}

/// The sources with a table checked that the caller may see: by
/// `quality:ViewSources` on the source, or `quality:ViewResults` on one of
/// its datasets; each with its state and the datasets whose results the
/// caller may view.
#[utoipa::path(get, path = "/quality/source-dashboards", operation_id = "quality_source_dashboards",
    tag = "sources", responses((status = 200, body = SourceDashboardList), (status = 503)))]
async fn list(State(api): State<Api>, Extension(caller): Extension<Caller>) -> Response {
    let Some(docs) = &api.documents else {
        return Json(SourceDashboardList { sources: vec![] }).into_response();
    };
    let names: Vec<String> =
        match sqlx::query_scalar("SELECT name FROM quality.sources ORDER BY name")
            .fetch_all(&api.pool)
            .await
        {
            Ok(n) => n,
            Err(e) => return unavailable("source dashboards", &e),
        };
    let mut by = match mapped(api.catalog.as_ref()).await {
        Ok(b) => b,
        Err(e) => {
            tracing::warn!(cause = %e, "source dashboards: the mappings were not read");
            return refuse(StatusCode::SERVICE_UNAVAILABLE, "catalog_unreachable");
        }
    };
    let last = api.reports.last();
    let mut out = vec![];
    for source in names {
        let all = by.remove(&source).unwrap_or_default();
        let readable = all
            .iter()
            .any(|d| caller.can(VIEW_RESULTS, &format!("pipeline/{d}")));
        if !readable && !caller.can(VIEW, &resource(&source)) {
            continue;
        }
        let doc = match docs.read(&source).await {
            Ok(d) => d,
            Err(e) => {
                tracing::warn!(source, cause = %e, "source dashboards: the catalog did not answer");
                return refuse(
                    StatusCode::SERVICE_UNAVAILABLE,
                    crate::refusal::catalog_code(&e),
                );
            }
        };
        let checked = sd::chosen(doc.as_deref());
        let chosen = sd::kept(&checked, &all);
        if chosen.is_empty() {
            continue;
        }
        // The checked tables the dashboard shows now, that the caller reads.
        let datasets: Vec<String> = chosen
            .iter()
            .filter(|d| caller.can(VIEW_RESULTS, &format!("pipeline/{d}")))
            .filter(|d| last.as_ref().is_some_and(|(r, _)| r.shows(&source, d)))
            .cloned()
            .collect();
        out.push(SourceDashboardItem {
            state: sd::state(&source, true, true, last.as_ref().map(|(r, a)| (r, *a))),
            datasets,
            source,
        });
    }
    Json(SourceDashboardList { sources: out }).into_response()
}

/// Checks every table mapped from the source (its dashboard made with all
/// of them), or none (its dashboard removed), on `main`.
#[utoipa::path(put, path = "/quality/sources/{source}/dashboard", operation_id = "quality_save_source_dashboard",
    tag = "sources", params(("source" = String, Path)), request_body = SourceDashboardBody,
    responses((status = 200, body = SourceDashboardSaved), (status = 403), (status = 404),
        (status = 409, description = "`no_datasets`: no table is mapped from the source"), (status = 503)))]
async fn save(
    State(api): State<Api>,
    Extension(caller): Extension<Caller>,
    Path(source): Path<String>,
    Json(body): Json<SourceDashboardBody>,
) -> Response {
    if !caller.can(MANAGE, &resource(&source)) {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    match exists(&api.pool, &source).await {
        Ok(true) => {}
        Ok(false) => return refuse(StatusCode::NOT_FOUND, "not_found"),
        Err(e) => return unavailable("source dashboard", &e),
    }
    let Some(docs) = &api.documents else {
        return refuse(StatusCode::SERVICE_UNAVAILABLE, "catalog_not_configured");
    };
    let written = match docs.read(&source).await {
        Ok(d) => d.unwrap_or_default(),
        Err(e) => {
            tracing::warn!(source, cause = %e, "source dashboard: the catalog did not answer");
            return refuse(
                StatusCode::SERVICE_UNAVAILABLE,
                crate::refusal::catalog_code(&e),
            );
        }
    };
    let tables: BTreeSet<String> = if body.shown {
        match mapped(api.catalog.as_ref()).await {
            Ok(mut by) => by.remove(&source).unwrap_or_default().into_iter().collect(),
            Err(e) => {
                tracing::warn!(source, cause = %e, "source dashboard: the mappings were not read");
                return refuse(StatusCode::SERVICE_UNAVAILABLE, "catalog_unreachable");
            }
        }
    } else {
        BTreeSet::new()
    };
    if body.shown && tables.is_empty() {
        return refuse(StatusCode::CONFLICT, "no_datasets");
    }
    write_checks(docs.as_ref(), &caller, &source, &written, &tables, None).await
}

/// Writes the source's checked `tables` into its document (`written`, as
/// read), audited; `dataset` names the one table changed, for the log.
async fn write_checks(
    docs: &dyn SourceDocuments,
    caller: &Caller,
    source: &str,
    written: &str,
    tables: &BTreeSet<String>,
    dataset: Option<&str>,
) -> Response {
    let author = format!("{0} <{0}@accounts.invalid>", caller.account);
    let commit = match docs
        .write(source, &sd::with_chosen(written, tables), &author)
        .await
    {
        Ok(c) => c,
        Err(e) => {
            tracing::error!(source, cause = %e, "source dashboard: the check was not written");
            return refuse(
                StatusCode::SERVICE_UNAVAILABLE,
                crate::refusal::catalog_code(&e),
            );
        }
    };
    let entry = AuditEntry {
        action: MANAGE,
        resource: resource(source),
        change: Change::Changed,
    };
    if let Err(e) = caller.audit(entry).await {
        tracing::error!("source dashboard: audit: {e}");
        return refuse(StatusCode::SERVICE_UNAVAILABLE, "audit_unavailable");
    }
    tracing::info!(
        source,
        dataset,
        tables = tables.len(),
        "a source's quality dashboard changed"
    );
    Json(SourceDashboardSaved { commit }).into_response()
}

/// The source `dataset` is mapped from and that source's mapped datasets,
/// as `main` has the mappings; `None` when it is mapped from none.
async fn source_of(
    catalog: Option<&Arc<dyn Catalog>>,
    dataset: &str,
) -> Result<Option<(String, Vec<String>)>, String> {
    let by = mapped(catalog).await?;
    Ok(by
        .into_iter()
        .find(|(_, ds)| ds.iter().any(|d| d == dataset)))
}

/// A refusal, boxed (it is the large side of [`table_read`]'s answer).
fn boxed(status: StatusCode, code: &str) -> Box<Response> {
    Box::new(refuse(status, code))
}

/// What [`table_read`] read: the table's view, its source's document as
/// written and the source's checked tables still mapped.
struct TableRead {
    view: DatasetDashboardView,
    written: String,
    chosen: BTreeSet<String>,
}

/// A table's place in its source's dashboard, read for its page.
async fn table_read(api: &Api, caller: &Caller, dataset: &str) -> Result<TableRead, Box<Response>> {
    if !crate::job_grants::is_name(dataset) {
        return Err(boxed(StatusCode::NOT_FOUND, "not_found"));
    }
    let (source, datasets) = match source_of(api.catalog.as_ref(), dataset).await {
        Ok(Some(found)) => found,
        Ok(None) => return Err(boxed(StatusCode::NOT_FOUND, "not_mapped")),
        Err(e) => {
            tracing::warn!(dataset, cause = %e, "source dashboard: the mappings were not read");
            return Err(boxed(
                StatusCode::SERVICE_UNAVAILABLE,
                "catalog_unreachable",
            ));
        }
    };
    let pipeline = format!("pipeline/{dataset}");
    let views = caller.can(VIEW_RESULTS, &pipeline);
    if !views
        && !caller.can(crate::dataset_api::VIEW, &pipeline)
        && !caller.can(VIEW, &resource(&source))
    {
        return Err(boxed(StatusCode::FORBIDDEN, "forbidden"));
    }
    let Some(docs) = &api.documents else {
        return Err(boxed(
            StatusCode::SERVICE_UNAVAILABLE,
            "catalog_not_configured",
        ));
    };
    let doc = match docs.read(&source).await {
        Ok(d) => d,
        Err(e) => {
            tracing::warn!(source, cause = %e, "source dashboard: the catalog did not answer");
            return Err(boxed(
                StatusCode::SERVICE_UNAVAILABLE,
                crate::refusal::catalog_code(&e),
            ));
        }
    };
    let checked = sd::chosen(doc.as_deref());
    let chosen = sd::kept(&checked, &datasets);
    let last = api.reports.last();
    let report = last.as_ref().map(|(r, a)| (r, *a));
    let shown = chosen.contains(dataset);
    let view = DatasetDashboardView {
        dataset: dataset.to_string(),
        title: sd::title(&source),
        shown,
        state: sd::table_state(&source, dataset, shown, report),
        source_state: sd::state(&source, !checked.is_empty(), !chosen.is_empty(), report),
        others: u32::try_from(chosen.iter().filter(|d| *d != dataset).count()).unwrap_or(u32::MAX),
        manages: caller.can(MANAGE, &resource(&source)),
        views,
        source: source.clone(),
    };
    Ok(TableRead {
        view,
        written: doc.unwrap_or_default(),
        chosen,
    })
}

/// Whether a table is checked in its source's quality dashboard.
#[utoipa::path(get, path = "/quality/datasets/{dataset}/source-dashboard", operation_id = "quality_dataset_source_dashboard",
    tag = "sources", params(("dataset" = String, Path)),
    responses((status = 200, body = DatasetDashboardView), (status = 403),
        (status = 404, description = "`not_found`, or `not_mapped`: mapped from no source"), (status = 503)))]
async fn table_view(
    State(api): State<Api>,
    Extension(caller): Extension<Caller>,
    Path(dataset): Path<String>,
) -> Response {
    match table_read(&api, &caller, &dataset).await {
        Ok(read) => Json(read.view).into_response(),
        Err(r) => *r,
    }
}

/// Checks or unchecks a table in its source's quality dashboard, on
/// `main`: the first table checked makes the dashboard, the last one
/// unchecked removes it.
#[utoipa::path(put, path = "/quality/datasets/{dataset}/source-dashboard", operation_id = "quality_save_dataset_source_dashboard",
    tag = "sources", params(("dataset" = String, Path)), request_body = SourceDashboardBody,
    responses((status = 200, body = SourceDashboardSaved), (status = 403), (status = 404), (status = 503)))]
async fn table_save(
    State(api): State<Api>,
    Extension(caller): Extension<Caller>,
    Path(dataset): Path<String>,
    Json(body): Json<SourceDashboardBody>,
) -> Response {
    let TableRead {
        view,
        written,
        mut chosen,
    } = match table_read(&api, &caller, &dataset).await {
        Ok(read) => read,
        Err(r) => return *r,
    };
    if !view.manages {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    if body.shown {
        chosen.insert(dataset.clone());
    } else {
        chosen.remove(&dataset);
    }
    let Some(docs) = &api.documents else {
        return refuse(StatusCode::SERVICE_UNAVAILABLE, "catalog_not_configured");
    };
    write_checks(
        docs.as_ref(),
        &caller,
        &view.source,
        &written,
        &chosen,
        Some(&dataset),
    )
    .await
}

/// What the internal routes read.
#[derive(Clone)]
pub struct Internal {
    pub pool: PgPool,
    pub documents: Arc<dyn SourceDocuments>,
    pub catalog: Arc<dyn Catalog>,
    pub tokens: Arc<dyn MachineTokens>,
    /// Where BI's word is kept ([`Reports::global`] in the server).
    pub reports: Reports,
}

impl std::fmt::Debug for Internal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Internal").finish_non_exhaustive()
    }
}

/// The document, read now: every source's checked tables and the mappings on
/// `main`.
pub async fn read(
    pool: &PgPool,
    documents: &dyn SourceDocuments,
    catalog: &dyn Catalog,
) -> Result<Document, String> {
    let names: Vec<String> = sqlx::query_scalar("SELECT name FROM quality.sources ORDER BY name")
        .fetch_all(pool)
        .await
        .map_err(|e| e.to_string())?;
    let mut on = BTreeMap::new();
    for name in names {
        let chosen = sd::chosen(documents.read(&name).await?.as_deref());
        if !chosen.is_empty() {
            on.insert(name, chosen);
        }
    }
    let mut mapped = BTreeMap::new();
    if !on.is_empty() {
        for m in catalog.mappings().await? {
            let Ok(parsed) = crate::mapping::Mapping::parse(&m.yaml) else {
                continue;
            };
            if let Some(from) = &parsed.from {
                mapped.insert(m.dataset.clone(), from.value.source.clone());
            }
        }
    }
    Ok(sd::document(&on, &mapped))
}

/// `GET /internal/quality/v1/source-dashboards` and `PUT …/state`.
pub fn internal_routes(api: Internal) -> Router {
    Router::new()
        .route(PATH, get(internal_view))
        .route(STATE_PATH, put(internal_state))
        .with_state(api)
}

fn machine(api: &Internal, headers: &HeaderMap) -> bool {
    headers
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .and_then(|t| api.tokens.client(t))
        .is_some()
}

fn unauthorized() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        Json(json!({ "error": "unauthorized" })),
    )
        .into_response()
}

/// BI's word after a pass: kept as the last one (an error cut to 200 bytes).
async fn internal_state(
    State(api): State<Internal>,
    headers: HeaderMap,
    Json(mut report): Json<Report>,
) -> Response {
    if !machine(&api, &headers) {
        return unauthorized();
    }
    report.error = report
        .error
        .map(|e| e.chars().take(200).collect::<String>())
        .filter(|e| !e.trim().is_empty());
    if let Some(e) = &report.error {
        tracing::warn!(cause = %e, "source dashboards: BI's pass failed");
    }
    api.reports.put(report);
    StatusCode::NO_CONTENT.into_response()
}

async fn internal_view(State(api): State<Internal>, headers: HeaderMap) -> Response {
    if !machine(&api, &headers) {
        return unauthorized();
    }
    match read(&api.pool, api.documents.as_ref(), api.catalog.as_ref()).await {
        Ok(d) => Json(d).into_response(),
        Err(e) => {
            tracing::error!("source dashboards: {e}");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({ "error": "unavailable" })),
            )
                .into_response()
        }
    }
}

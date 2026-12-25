//! A source's loads watched (decision 0115), on the source's page
//! ("Seguimiento de cargas"):
//!
//! | Route | Does |
//! |---|---|
//! | `GET /quality/sources/{source}/monitoring` | the settings, each series' last loads, band and baselines, the loads out of range |
//! | `PUT /quality/sources/{source}/monitoring` | the settings written on `main` (the source's document's `monitoring:`) |
//! | `POST /quality/sources/{source}/monitoring/anomalies/{id}/accept` | `{reason?}`: the load absorbed into its baseline as normal |
//! | `POST /quality/sources/{source}/monitoring/anomalies/{id}/dismiss` | `{reason?}`: kept out of it |
//!
//! Reading asks `quality:ViewSources` on the source; the rest
//! `quality:ManageSources`, audited on `source/<s>`.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use contracts::{AuditEntry, Caller, Change};
use quality_load_watch::{self as lw, Overrides, Rules, Series, Settings, ZeroFrom};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use utoipa::{OpenApi, ToSchema};

use crate::catalog::Catalog;
use crate::files_api::{refuse, unavailable};
use crate::load_watch::Watch;
use crate::load_watch_store::{self as store, AnomalyRow, BaselineRow, LoadRow};
use crate::source_api::{MANAGE, VIEW};

/// The loads shown per series.
const LOADS: i64 = 30;
/// The longest reason kept.
const REASON_CHARS: usize = 500;

#[derive(Clone)]
struct Api {
    pool: PgPool,
    watch: Arc<Watch>,
    catalog: Option<Arc<dyn Catalog>>,
}

/// The routes.
pub fn routes(pool: PgPool, watch: Arc<Watch>, catalog: Option<Arc<dyn Catalog>>) -> Router {
    let base = "/quality/sources/{source}/monitoring";
    Router::new()
        .route(base, get(view).put(save))
        .route(&format!("{base}/anomalies/{{id}}/accept"), post(accept))
        .route(&format!("{base}/anomalies/{{id}}/dismiss"), post(dismiss))
        .with_state(Api {
            pool,
            watch,
            catalog,
        })
}

/// The routes' OpenAPI paths and schemas.
#[derive(Debug, OpenApi)]
#[openapi(
    paths(view, save, accept, dismiss),
    components(schemas(
        MonitoringView,
        SettingsBody,
        RulesBody,
        OverridesBody,
        NotifyBody,
        MeasuresBody,
        SeriesView,
        LoadRow,
        AnomalyRow,
        BaselineRow,
        DecisionBody,
        MonitoringSaved
    ))
)]
pub struct MonitoringDoc;

/// How a series is judged.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema)]
pub struct RulesBody {
    pub enabled: bool,
    /// `k`: out of range beyond ±k robust deviations (0.5 to 50).
    pub sensitivity: f64,
    pub weekly_seasonality: bool,
    /// 1 to 100.
    pub warmup_runs: u32,
    /// 0 to 1: the band is never narrower than this share of the
    /// expected value.
    pub min_relative_band: f64,
    /// `null`: by each series (yes for a files set loaded only by new
    /// files, no otherwise).
    pub zero_is_normal: Option<bool>,
}

/// Some of [`RulesBody`] for one table or set.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, ToSchema)]
pub struct OverridesBody {
    pub enabled: Option<bool>,
    pub sensitivity: Option<f64>,
    pub weekly_seasonality: Option<bool>,
    pub warmup_runs: Option<u32>,
    pub min_relative_band: Option<f64>,
    pub zero_is_normal: Option<bool>,
}

/// Where a load out of range is told.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema)]
pub struct NotifyBody {
    pub mail: bool,
    pub bell: bool,
}

/// A load's other measures watched (the same rules judge them; only a
/// rise is out of range).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema)]
pub struct MeasuresBody {
    /// The share of a files load's rows sent to rejects.
    pub rejected_share: bool,
    /// How long a load took.
    pub duration: bool,
}

impl Default for MeasuresBody {
    fn default() -> Self {
        Self {
            rejected_share: true,
            duration: true,
        }
    }
}

/// A source's monitoring settings.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SettingsBody {
    pub rules: RulesBody,
    pub notify: NotifyBody,
    /// Both on when left out.
    #[serde(default)]
    pub measures: MeasuresBody,
    #[serde(default)]
    pub tables: BTreeMap<String, OverridesBody>,
}

impl From<&Settings> for SettingsBody {
    fn from(s: &Settings) -> Self {
        let r = s.rules;
        Self {
            rules: RulesBody {
                enabled: r.enabled,
                sensitivity: r.sensitivity,
                weekly_seasonality: r.weekly_seasonality,
                warmup_runs: r.warmup_runs,
                min_relative_band: r.min_relative_band,
                zero_is_normal: r.zero_is_normal,
            },
            notify: NotifyBody {
                mail: s.notify.mail,
                bell: s.notify.bell,
            },
            measures: MeasuresBody {
                rejected_share: s.measures.rejected_share,
                duration: s.measures.duration,
            },
            tables: s
                .tables
                .iter()
                .map(|(k, o)| {
                    (
                        k.clone(),
                        OverridesBody {
                            enabled: o.enabled,
                            sensitivity: o.sensitivity,
                            weekly_seasonality: o.weekly_seasonality,
                            warmup_runs: o.warmup_runs,
                            min_relative_band: o.min_relative_band,
                            zero_is_normal: o.zero_is_normal,
                        },
                    )
                })
                .collect(),
        }
    }
}

impl SettingsBody {
    fn settings(&self) -> Settings {
        let r = self.rules;
        Settings {
            rules: Rules {
                enabled: r.enabled,
                sensitivity: r.sensitivity,
                weekly_seasonality: r.weekly_seasonality,
                warmup_runs: r.warmup_runs,
                min_relative_band: r.min_relative_band,
                zero_is_normal: r.zero_is_normal,
            },
            notify: lw::Notify {
                mail: self.notify.mail,
                bell: self.notify.bell,
            },
            measures: lw::Measures {
                rejected_share: self.measures.rejected_share,
                duration: self.measures.duration,
            },
            tables: self
                .tables
                .iter()
                .map(|(k, o)| {
                    (
                        k.clone(),
                        Overrides {
                            enabled: o.enabled,
                            sensitivity: o.sensitivity,
                            weekly_seasonality: o.weekly_seasonality,
                            warmup_runs: o.warmup_runs,
                            min_relative_band: o.min_relative_band,
                            zero_is_normal: o.zero_is_normal,
                        },
                    )
                })
                .collect(),
        }
    }
}

/// A series: a table (or files set) of the source.
#[derive(Debug, Serialize, ToSchema)]
pub struct SeriesView {
    pub table: String,
    /// Whether a dataset maps it now.
    pub mapped: bool,
    /// Its newest loads, newest first.
    pub loads: Vec<LoadRow>,
    /// Its baselines, one per slot.
    pub baselines: Vec<BaselineRow>,
    /// The band its next load is judged against in each slot (none while
    /// it learns): `{slot: [low, high]}`.
    pub bands: BTreeMap<String, [f64; 2]>,
    pub open: usize,
    /// `new_files`: a files set loaded only by new files; else `rows`.
    #[schema(value_type = String)]
    pub kind: Series,
    /// Whether a load of no row is normal here, as resolved.
    pub zero_is_normal: bool,
    /// `table` (its override), `source`, or `default` (the kind's).
    #[schema(value_type = String)]
    pub zero_from: ZeroFrom,
}

/// A source's loads watched.
#[derive(Debug, Serialize, ToSchema)]
pub struct MonitoringView {
    pub source: String,
    pub settings: SettingsBody,
    /// Whether the settings were written (else the defaults).
    pub written: bool,
    /// Whether the caller may change them and decide on loads.
    pub manages: bool,
    pub series: Vec<SeriesView>,
    pub anomalies: Vec<AnomalyRow>,
}

/// A decision on a load out of range.
#[derive(Debug, Default, Deserialize, ToSchema)]
pub struct DecisionBody {
    /// Why, at most 500 characters.
    pub reason: Option<String>,
}

/// `main`'s commit after the settings were written.
#[derive(Debug, Serialize, ToSchema)]
pub struct MonitoringSaved {
    pub commit: String,
}

fn resource(source: &str) -> String {
    format!("source/{source}")
}

async fn exists(pool: &PgPool, source: &str) -> Result<bool, sqlx::Error> {
    Ok(crate::source_store::driver_of(pool, source)
        .await?
        .is_some())
}

/// The tables (or sets) of `source` some dataset maps now, each with its
/// series' kind (a table mapped twice is of new files only when every
/// mapping loads only new files).
async fn mapped(api: &Api, source: &str, files: bool) -> BTreeMap<String, Series> {
    let mut out = BTreeMap::new();
    let Some(c) = &api.catalog else {
        return out;
    };
    let Ok(all) = c.mappings().await else {
        return out;
    };
    for m in all
        .iter()
        .filter_map(|m| crate::mapping::Mapping::parse(&m.yaml).ok())
    {
        let Some(f) = &m.from else { continue };
        if f.value.source != source {
            continue;
        }
        let table = if files {
            crate::load_watch::set_name(&f.value.table)
        } else {
            f.value.table.clone()
        };
        let kind = crate::load_watch::series_of(&m, files);
        out.entry(table)
            .and_modify(|k| {
                if kind == Series::Rows {
                    *k = Series::Rows;
                }
            })
            .or_insert(kind);
    }
    out
}

/// A source's settings, loads, bands and loads out of range.
#[utoipa::path(get, path = "/quality/sources/{source}/monitoring", operation_id = "quality_load_monitoring",
    tag = "sources", params(("source" = String, Path)),
    responses((status = 200, body = MonitoringView), (status = 403), (status = 404), (status = 503)))]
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
        Err(e) => return unavailable("monitoring", &e),
    }
    let written = match &api.watch.documents {
        Some(d) => d.read(&source).await.ok().flatten().is_some(),
        None => false,
    };
    let settings = api.watch.settings(&source).await;
    let files = crate::files_api::is_files_source(&api.pool, &source)
        .await
        .unwrap_or(false);
    let (loads, baselines, mut anomalies) = match tokio::try_join!(
        store::recent(&api.pool, &source, LOADS),
        store::baselines(&api.pool, &source),
        store::anomalies(&api.pool, &source),
    ) {
        Ok(x) => x,
        Err(e) => return unavailable("monitoring", &e),
    };
    if anomalies.iter().any(|a| a.decided_by.is_some()) {
        let emails = crate::files::emails(api.watch.names.as_deref()).await;
        for a in &mut anomalies {
            a.decided_by_email = a.decided_by.as_ref().and_then(|d| emails.get(d).cloned());
        }
    }
    let mapped = mapped(&api, &source, files).await;
    let series = series_of(&settings, &mapped, loads, baselines, &anomalies);
    Json(MonitoringView {
        source: source.clone(),
        settings: SettingsBody::from(&settings),
        written,
        manages: caller.can(MANAGE, &resource(&source)),
        series,
        anomalies,
    })
    .into_response()
}

/// Each series of a mapped table or with loads kept, by table.
fn series_of(
    settings: &Settings,
    mapped: &BTreeMap<String, Series>,
    loads: Vec<(String, LoadRow)>,
    baselines: Vec<BaselineRow>,
    anomalies: &[AnomalyRow],
) -> Vec<SeriesView> {
    let mut by: BTreeMap<String, SeriesView> = BTreeMap::new();
    let kind = |t: &str| mapped.get(t).copied().unwrap_or_default();
    let entry = |by: &mut BTreeMap<String, SeriesView>, t: &str| {
        if !by.contains_key(t) {
            let (zero_is_normal, zero_from) = settings.zero_of(t, kind(t));
            by.insert(
                t.to_string(),
                SeriesView {
                    table: t.to_string(),
                    mapped: mapped.contains_key(t),
                    kind: kind(t),
                    zero_is_normal,
                    zero_from,
                    loads: Vec::new(),
                    baselines: Vec::new(),
                    bands: BTreeMap::new(),
                    open: anomalies
                        .iter()
                        .filter(|a| a.source_table == t && a.state == "open")
                        .count(),
                },
            );
        }
    };
    for t in mapped.keys() {
        entry(&mut by, t);
    }
    for (t, l) in loads {
        entry(&mut by, &t);
        if let Some(s) = by.get_mut(&t) {
            s.loads.push(l);
        }
    }
    for b in baselines {
        entry(&mut by, &b.source_table);
        let rules = settings.rules_of(&b.source_table, kind(&b.source_table));
        let learned = lw::Baseline {
            center: b.center,
            dispersion: b.dispersion,
            n: u32::try_from(b.n).unwrap_or(0),
            ..lw::Baseline::default()
        };
        if let Some(s) = by.get_mut(&b.source_table) {
            if let Some(band) = learned.band(&rules) {
                s.bands.insert(b.slot.clone(), [band.low, band.high]);
            }
            s.baselines.push(b);
        }
    }
    by.into_values().collect()
}

/// Writes a source's settings on `main`.
#[utoipa::path(put, path = "/quality/sources/{source}/monitoring", operation_id = "quality_save_load_monitoring",
    tag = "sources", params(("source" = String, Path)), request_body = SettingsBody,
    responses((status = 200, body = MonitoringSaved), (status = 403), (status = 404),
        (status = 422, description = "`{field}: {why}`: a value out of its range"),
        (status = 503)))]
async fn save(
    State(api): State<Api>,
    Extension(caller): Extension<Caller>,
    Path(source): Path<String>,
    Json(body): Json<SettingsBody>,
) -> Response {
    if !caller.can(MANAGE, &resource(&source)) {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    match exists(&api.pool, &source).await {
        Ok(true) => {}
        Ok(false) => return refuse(StatusCode::NOT_FOUND, "not_found"),
        Err(e) => return unavailable("monitoring", &e),
    }
    let settings = body.settings();
    if let Err(why) = lw::settings::check(&settings) {
        return refuse(StatusCode::UNPROCESSABLE_ENTITY, &why);
    }
    let Some(docs) = &api.watch.documents else {
        return refuse(StatusCode::SERVICE_UNAVAILABLE, "catalog_not_configured");
    };
    // The document's other lines (its dashboard's, decision 0116) kept.
    let written = match docs.read(&source).await {
        Ok(d) => d.unwrap_or_default(),
        Err(e) => {
            tracing::error!(source, cause = %e, "load watch: the settings were not written");
            return refuse(
                StatusCode::SERVICE_UNAVAILABLE,
                crate::refusal::catalog_code(&e),
            );
        }
    };
    let body = crate::config_export::with_monitoring(&written, Some(&lw::write(&settings)));
    let author = format!("{0} <{0}@accounts.invalid>", caller.account);
    let commit = match docs.write(&source, &body, &author).await {
        Ok(c) => c,
        Err(e) => {
            tracing::error!(source, cause = %e, "load watch: the settings were not written");
            return refuse(
                StatusCode::SERVICE_UNAVAILABLE,
                crate::refusal::catalog_code(&e),
            );
        }
    };
    let entry = AuditEntry {
        action: MANAGE,
        resource: resource(&source),
        change: Change::Changed,
    };
    if let Err(e) = caller.audit(entry).await {
        tracing::error!("load watch: audit: {e}");
        return refuse(StatusCode::SERVICE_UNAVAILABLE, "audit_unavailable");
    }
    Json(MonitoringSaved { commit }).into_response()
}

/// Accepts a load out of range as normal: absorbed into its baseline.
#[utoipa::path(post, path = "/quality/sources/{source}/monitoring/anomalies/{id}/accept",
    operation_id = "quality_accept_load_anomaly", tag = "sources",
    params(("source" = String, Path), ("id" = String, Path)), request_body = DecisionBody,
    responses((status = 204), (status = 403), (status = 404),
        (status = 409, description = "`not_open`: already decided, or part of a level shift"),
        (status = 422, description = "`reason`: too long"), (status = 503)))]
async fn accept(
    state: State<Api>,
    caller: Extension<Caller>,
    path: Path<(String, String)>,
    body: Option<Json<DecisionBody>>,
) -> Response {
    decide(state, caller, path, body, "accepted").await
}

/// Dismisses a load out of range: kept out of its baseline.
#[utoipa::path(post, path = "/quality/sources/{source}/monitoring/anomalies/{id}/dismiss",
    operation_id = "quality_dismiss_load_anomaly", tag = "sources",
    params(("source" = String, Path), ("id" = String, Path)), request_body = DecisionBody,
    responses((status = 204), (status = 403), (status = 404),
        (status = 409, description = "`not_open`"), (status = 422), (status = 503)))]
async fn dismiss(
    state: State<Api>,
    caller: Extension<Caller>,
    path: Path<(String, String)>,
    body: Option<Json<DecisionBody>>,
) -> Response {
    decide(state, caller, path, body, "dismissed").await
}

async fn decide(
    State(api): State<Api>,
    Extension(caller): Extension<Caller>,
    Path((source, id)): Path<(String, String)>,
    body: Option<Json<DecisionBody>>,
    state: &'static str,
) -> Response {
    if !caller.can(MANAGE, &resource(&source)) {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    let Ok(id) = uuid::Uuid::parse_str(&id) else {
        return refuse(StatusCode::NOT_FOUND, "not_found");
    };
    let reason = body
        .and_then(|b| b.0.reason)
        .map(|r| r.trim().to_string())
        .filter(|r| !r.is_empty());
    if reason
        .as_ref()
        .is_some_and(|r| r.chars().count() > REASON_CHARS)
    {
        return refuse(StatusCode::UNPROCESSABLE_ENTITY, "reason");
    }
    let settings = api.watch.settings(&source).await;
    let files = crate::files_api::is_files_source(&api.pool, &source)
        .await
        .unwrap_or(false);
    let kinds = mapped(&api, &source, files).await;
    let table = match decided(
        &api.pool,
        (&settings, &kinds),
        (&source, id),
        state,
        (&caller.account, reason.as_deref()),
    )
    .await
    {
        Ok(Ok(table)) => table,
        Ok(Err(code)) => return code,
        Err(e) => return unavailable("monitoring", &e),
    };
    let entry = AuditEntry {
        action: MANAGE,
        resource: resource(&source),
        change: Change::Changed,
    };
    if let Err(e) = caller.audit(entry).await {
        tracing::error!("load watch: audit: {e}");
    }
    tracing::info!(source, table, anomaly = %id, decision = state, "load out of range decided");
    StatusCode::NO_CONTENT.into_response()
}

/// The decision kept, and an accepted load absorbed into its slot's
/// baseline, in one transaction: its table, or the refusal.
async fn decided(
    pool: &PgPool,
    (settings, kinds): (&Settings, &BTreeMap<String, Series>),
    (source, id): (&str, uuid::Uuid),
    state: &str,
    (by, reason): (&str, Option<&str>),
) -> Result<Result<String, Response>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let Some((a, slot)) = store::anomaly_for_update(&mut tx, source, id).await? else {
        return Ok(Err(refuse(StatusCode::NOT_FOUND, "not_found")));
    };
    if a.state != "open" {
        return Ok(Err(refuse(StatusCode::CONFLICT, "not_open")));
    }
    if state == "accepted" {
        let kind = kinds.get(&a.source_table).copied().unwrap_or_default();
        let rules = settings.rules_of(&a.source_table, kind);
        let key = (source, a.source_table.as_str(), slot.as_str());
        let b = store::baseline_for_update(&mut tx, key).await?;
        let rows = u64::try_from(a.rows_loaded).unwrap_or(0);
        let b = lw::accept(b, &rules, rows);
        store::keep_baseline(&mut tx, key, &b).await?;
    }
    store::decide(&mut tx, id, (state, by, reason)).await?;
    tx.commit().await?;
    Ok(Ok(a.source_table))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_go_through_the_body_unchanged() {
        let s = lw::parse(Some(
            "monitoring:\n  sensitivity: 4\n  notify: {mail: false, bell: true}\n  tables:\n    a.b.c: {zero_is_normal: true}\n",
        ))
        .unwrap();
        assert_eq!(SettingsBody::from(&s).settings(), s);
    }
}

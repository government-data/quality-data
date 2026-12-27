//! A files source's page (decision 0114, amendment of 2026-12-24):
//!
//! | Route | Does |
//! |---|---|
//! | `GET /quality/sources/{source}/files/overview` | location (and whether its bucket is a data bucket with layers), files, sets, counts |
//! | `GET /quality/sources/{source}/sets/proposal` | sets proposed for the files no set takes: one per sub-folder, else by name |
//! | `POST /quality/sources/{source}/files/check` | checks the files not checked yet against their sets (200 at a time) |
//! | `POST /quality/sources/{source}/sets/{series}/{part}/accept` | `{name}`: a changed file accepted (a new version of the format, or the same for values only) |
//! | `POST /quality/sources/{source}/sets/{series}/{part}/discard` | `{name}`: a changed file never read |
//! | `PUT /quality/sources/{source}/sets/{series}/{part}/on-change` | `{on_change}`: `skip` (default) or `stop` |
//! | `POST /quality/sources/{source}/sets/{series}/{part}/rename` | `{to}`: refused `409 set_in_use` while a dataset maps it |
//! | `DELETE /quality/sources/{source}/sets/{series}/{part}` | the set and its format; refused `409 set_in_use` likewise |
//! | `POST /quality/sources/{source}/sets/{series}/{part}/sample` | its newest readable file converted now, so its table has rows to profile before any cut |
//!
//! Reading asks `quality:ViewSources` on the source; the rest
//! `quality:ManageSources` (the sample also `quality:ManageDatasets`).
//! Changes are audited on `source/<s>/layout/<series>/<part>`.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Extension, Json, Router};
use contracts::{AuditEntry, Caller, Change};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgPool;
use utoipa::{OpenApi, ToSchema};

use crate::catalog::Catalog;
use crate::files_api::{is_files_source, refuse, unavailable, LakeFiles};
use crate::files_location::Locations;
use crate::files_overview::{self, Overview};
use crate::files_sets::{self, Checked};
use crate::files_sets_ops::{self as ops, Refused};
use crate::source_api::{MANAGE, VIEW};

/// What the routes reach.
#[derive(Clone)]
#[allow(missing_debug_implementations)]
pub struct Ports {
    pub pool: PgPool,
    pub catalog: Option<Arc<dyn Catalog>>,
    pub lake: Option<Arc<dyn LakeFiles>>,
    pub locations: Option<Arc<dyn Locations>>,
    /// The core's layers buckets (for the location's progress).
    pub layers: Option<Arc<dyn crate::layers_install::LakeLayers>>,
}

/// The routes.
pub fn routes(ports: Ports) -> Router {
    let set = "/quality/sources/{source}/sets/{series}/{part}";
    Router::new()
        .route("/quality/sources/{source}/files/overview", get(overview))
        .route("/quality/sources/{source}/sets/proposal", get(proposal))
        .route("/quality/sources/{source}/files/check", post(check))
        .route(&format!("{set}/accept"), post(accept))
        .route(&format!("{set}/discard"), post(discard))
        .route(&format!("{set}/on-change"), put(on_change))
        .route(&format!("{set}/on-arrival"), put(on_arrival))
        .route(&format!("{set}/rename"), post(rename))
        .route(set, delete(remove))
        .route(&format!("{set}/sample"), post(sample))
        .with_state(ports)
}

#[derive(Debug, OpenApi)]
#[openapi(
    paths(
        overview, proposal, check, accept, discard, on_change, on_arrival, rename, remove, sample
    ),
    components(schemas(
        Overview,
        crate::files_overview::OverviewFile,
        crate::files_overview::OverviewSet,
        crate::files_overview::FileVerdict,
        crate::files_sets::Check,
        Checked,
        ProposedOut,
        FileIn,
        OnChangeIn,
        OnArrivalIn,
        RenameIn,
        AcceptedOut,
        SampleOut
    ))
)]
pub struct SetsDoc;

/// A proposed set.
#[derive(Debug, Serialize, ToSchema)]
pub struct ProposedOut {
    pub series: String,
    pub folder: String,
    pub pattern: String,
    pub files: Vec<String>,
    pub sample: String,
}

/// A file of the set, by name.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct FileIn {
    pub name: String,
}

/// What a cut does with a changed file.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct OnChangeIn {
    /// `skip` or `stop`.
    pub on_change: String,
}

/// When the set's datasets are cut.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct OnArrivalIn {
    /// `schedule` (their schedules; a fire with no new file waits for
    /// one) or `arrival` (as soon as a file of the set arrives and matches
    /// its format).
    pub on_arrival: String,
}

/// A set's new name.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RenameIn {
    pub to: String,
}

/// The version that reads the accepted file.
#[derive(Debug, Serialize, ToSchema)]
pub struct AcceptedOut {
    pub version: i32,
    /// A new version of the format (its new columns in the set's table).
    pub new_version: bool,
}

/// The file converted for the set's table, if any.
#[derive(Debug, Serialize, ToSchema)]
pub struct SampleOut {
    pub file: Option<String>,
}

async fn files_source(pool: &PgPool, source: &str) -> Result<(), Box<Response>> {
    match is_files_source(pool, source).await {
        Ok(true) => Ok(()),
        Ok(false) => Err(Box::new(refuse(StatusCode::NOT_FOUND, "not_found"))),
        Err(e) => Err(Box::new(unavailable("source", &e))),
    }
}

fn refused(r: Refused) -> Response {
    match r {
        Refused::NotFound => refuse(StatusCode::NOT_FOUND, "not_found"),
        Refused::NotChanged => refuse(StatusCode::CONFLICT, "not_changed"),
        Refused::CannotAccept(why) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({ "error": "cannot_accept", "reason": why })),
        )
            .into_response(),
        Refused::InUse(datasets) => (
            StatusCode::CONFLICT,
            Json(json!({ "error": "set_in_use", "datasets": datasets })),
        )
            .into_response(),
        Refused::Exists => refuse(StatusCode::CONFLICT, "set_exists"),
        Refused::Store(e) => unavailable("sets", &e),
    }
}

async fn audited(caller: &Caller, (source, series, part): (&str, &str, &str), change: Change) {
    let entry = AuditEntry {
        action: MANAGE,
        resource: format!("source/{source}/layout/{series}/{part}"),
        change,
    };
    if let Err(e) = caller.audit(entry).await {
        tracing::warn!(source, series, part, "a set's change not audited: {e}");
    }
}

/// The store the source's raw files are read from.
async fn store(p: &Ports, source: &str) -> Result<Arc<dyn LakeFiles>, Box<Response>> {
    match crate::files_location::raw_store(p.locations.as_ref(), p.lake.as_ref(), &p.pool, source)
        .await
    {
        Ok(Some(s)) => Ok(s),
        Ok(None) => Err(Box::new(refuse(
            StatusCode::SERVICE_UNAVAILABLE,
            "lake_not_configured",
        ))),
        Err(f) => Err(Box::new(refuse(StatusCode::UNPROCESSABLE_ENTITY, f.code()))),
    }
}

/// The source's page state.
#[utoipa::path(get, path = "/quality/sources/{source}/files/overview",
    operation_id = "quality_files_overview", tag = "files",
    params(("source" = String, Path, description = "The files source")),
    responses((status = 200, body = Overview), (status = 403), (status = 404)))]
async fn overview(
    State(p): State<Ports>,
    Extension(caller): Extension<Caller>,
    Path(source): Path<String>,
) -> Response {
    if !caller.can(VIEW, &format!("source/{source}")) {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    if let Err(r) = files_source(&p.pool, &source).await {
        return *r;
    }
    match state(&p, &source).await {
        Ok(mut o) => {
            mask_files(&caller, &mut o);
            Json(o).into_response()
        }
        Err(r) => *r,
    }
}

/// Each file's header and trailer fields masked for whoever may not see
/// the personal data of every dataset that reads it (of every dataset,
/// when none maps its sets).
fn mask_files(caller: &Caller, o: &mut Overview) {
    let readers: Vec<Vec<String>> = o
        .files
        .iter()
        .map(|f| files_overview::readers_of(o, f))
        .collect();
    for (f, readers) in o.files.iter_mut().zip(readers) {
        if f.metadata.is_empty() && f.controls.is_empty() {
            continue;
        }
        if !crate::personal_data::on_datasets(caller, &readers) {
            crate::files_layouts_preview::mask_read(&mut f.metadata, &mut f.controls);
            f.masked = true;
        }
    }
}

async fn state(p: &Ports, source: &str) -> Result<Overview, Box<Response>> {
    let mappings = match &p.catalog {
        Some(c) => c.mappings().await.unwrap_or_else(|e| {
            tracing::warn!(source, "files overview: the catalog's mappings: {e}");
            Vec::new()
        }),
        None => Vec::new(),
    };
    let mut o = files_overview::of(&p.pool, source, &mappings)
        .await
        .map_err(|e| Box::new(unavailable("overview", &e)))?;
    let location = crate::files_location::location_of(&p.pool, source)
        .await
        .map_err(|e| Box::new(unavailable("source", &e)))?;
    o.location = location.kind().into();
    o.uploads = location.takes_uploads();
    if let Some((b, prefix)) = location.bucket_prefix() {
        o.bucket = Some(b.to_string());
        o.prefix = Some(prefix.to_string());
    }
    if let quality_files::location::Location::Lake { bucket, .. } = &location {
        if let Some(l) = &p.locations {
            o.data_bucket = l.data_buckets().await.ok().map(|bs| bs.contains(bucket));
        }
        o.layers = crate::gold_install::installed_layers(&p.pool)
            .await
            .ok()
            .map(|ls| ls.contains(bucket));
        let marked = match &p.layers {
            Some(l) => l
                .buckets()
                .await
                .ok()
                .map(|bs| bs.iter().any(|b| &b.bucket == bucket)),
            None => None,
        };
        let installed = o.layers == Some(true);
        let install = crate::layers_progress::install_facts(&p.pool, bucket, installed)
            .await
            .ok()
            .flatten();
        o.layers_progress = Some(crate::layers_progress::progress(
            &crate::layers_progress::Facts {
                data_bucket: o.data_bucket,
                marked,
                installed,
                install,
            },
        ));
    }
    if let Ok(Some((state, error))) = crate::files_events_subs::state_of(&p.pool, source).await {
        o.events = Some(state);
        o.events_error = error;
    }
    o.last = crate::files_location::last_listing(&p.pool, source)
        .await
        .map_err(|e| Box::new(unavailable("listing", &e)))?;
    Ok(o)
}

/// The sets proposed for the files no set takes.
#[utoipa::path(get, path = "/quality/sources/{source}/sets/proposal",
    operation_id = "quality_sets_proposal", tag = "files",
    params(("source" = String, Path, description = "The files source")),
    responses((status = 200, body = Vec<ProposedOut>), (status = 403), (status = 404)))]
async fn proposal(
    State(p): State<Ports>,
    Extension(caller): Extension<Caller>,
    Path(source): Path<String>,
) -> Response {
    if !caller.can(VIEW, &format!("source/{source}")) {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    if let Err(r) = files_source(&p.pool, &source).await {
        return *r;
    }
    match files_overview::of(&p.pool, &source, &[]).await {
        Ok(o) => Json(
            files_overview::proposal(&o)
                .into_iter()
                .map(|s| ProposedOut {
                    series: s.series,
                    folder: s.folder,
                    pattern: s.pattern,
                    files: s.files,
                    sample: s.sample,
                })
                .collect::<Vec<_>>(),
        )
        .into_response(),
        Err(e) => unavailable("overview", &e),
    }
}

/// Checks the files not checked yet.
#[utoipa::path(post, path = "/quality/sources/{source}/files/check",
    operation_id = "quality_check_files", tag = "files",
    params(("source" = String, Path, description = "The files source")),
    responses((status = 200, body = Checked), (status = 403), (status = 404), (status = 422), (status = 503)))]
async fn check(
    State(p): State<Ports>,
    Extension(caller): Extension<Caller>,
    Path(source): Path<String>,
) -> Response {
    if !caller.can(MANAGE, &format!("source/{source}")) {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    if let Err(r) = files_source(&p.pool, &source).await {
        return *r;
    }
    let s = match store(&p, &source).await {
        Ok(s) => s,
        Err(r) => return *r,
    };
    match files_sets::check_pending(&p.pool, &source, s.as_ref(), None, 200).await {
        Ok(c) => Json(c).into_response(),
        Err(e) => unavailable("check", &e),
    }
}

fn manages(caller: &Caller, source: &str) -> Result<(), Box<Response>> {
    if caller.can(MANAGE, &format!("source/{source}")) {
        Ok(())
    } else {
        Err(Box::new(refuse(StatusCode::FORBIDDEN, "forbidden")))
    }
}

/// Accepts a changed file.
#[utoipa::path(post, path = "/quality/sources/{source}/sets/{series}/{part}/accept",
    operation_id = "quality_accept_file", tag = "files", request_body = FileIn,
    params(("source" = String, Path), ("series" = String, Path), ("part" = String, Path)),
    responses((status = 200, body = AcceptedOut), (status = 403), (status = 404),
        (status = 409, description = "`not_changed`"),
        (status = 422, description = "`cannot_accept` (`reason`: `file_unreadable`, `sheet_gone`, `layout_columns`)")))]
async fn accept(
    State(p): State<Ports>,
    Extension(caller): Extension<Caller>,
    Path((source, series, part)): Path<(String, String, String)>,
    Json(body): Json<FileIn>,
) -> Response {
    if let Err(r) = manages(&caller, &source) {
        return *r;
    }
    let s = match store(&p, &source).await {
        Ok(s) => s,
        Err(r) => return *r,
    };
    let at = (source.as_str(), series.as_str(), part.as_str());
    match ops::accept(&p.pool, s.as_ref(), at, &body.name, &caller.account).await {
        Ok(a) => {
            audited(&caller, at, Change::Changed).await;
            Json(AcceptedOut {
                version: a.version,
                new_version: a.new_version,
            })
            .into_response()
        }
        Err(r) => refused(r),
    }
}

/// Discards a changed file.
#[utoipa::path(post, path = "/quality/sources/{source}/sets/{series}/{part}/discard",
    operation_id = "quality_discard_file", tag = "files", request_body = FileIn,
    params(("source" = String, Path), ("series" = String, Path), ("part" = String, Path)),
    responses((status = 204), (status = 403), (status = 404), (status = 409, description = "`not_changed`")))]
async fn discard(
    State(p): State<Ports>,
    Extension(caller): Extension<Caller>,
    Path((source, series, part)): Path<(String, String, String)>,
    Json(body): Json<FileIn>,
) -> Response {
    if let Err(r) = manages(&caller, &source) {
        return *r;
    }
    let at = (source.as_str(), series.as_str(), part.as_str());
    match ops::discard(&p.pool, at, &body.name, &caller.account).await {
        Ok(()) => {
            audited(&caller, at, Change::Changed).await;
            StatusCode::NO_CONTENT.into_response()
        }
        Err(r) => refused(r),
    }
}

/// What a cut does with a changed file of the set.
#[utoipa::path(put, path = "/quality/sources/{source}/sets/{series}/{part}/on-change",
    operation_id = "quality_set_on_change", tag = "files", request_body = OnChangeIn,
    params(("source" = String, Path), ("series" = String, Path), ("part" = String, Path)),
    responses((status = 204), (status = 403), (status = 404), (status = 422, description = "`on_change`")))]
async fn on_change(
    State(p): State<Ports>,
    Extension(caller): Extension<Caller>,
    Path((source, series, part)): Path<(String, String, String)>,
    Json(body): Json<OnChangeIn>,
) -> Response {
    if let Err(r) = manages(&caller, &source) {
        return *r;
    }
    if !matches!(body.on_change.as_str(), "skip" | "stop") {
        return refuse(StatusCode::UNPROCESSABLE_ENTITY, "on_change");
    }
    let at = (source.as_str(), series.as_str(), part.as_str());
    match ops::on_change(&p.pool, at, &body.on_change).await {
        Ok(()) => {
            audited(&caller, at, Change::Changed).await;
            StatusCode::NO_CONTENT.into_response()
        }
        Err(r) => refused(r),
    }
}

/// When the set's datasets are cut: on their schedules or as a file of
/// the set arrives.
#[utoipa::path(put, path = "/quality/sources/{source}/sets/{series}/{part}/on-arrival",
    operation_id = "quality_set_on_arrival", tag = "files", request_body = OnArrivalIn,
    params(("source" = String, Path), ("series" = String, Path), ("part" = String, Path)),
    responses((status = 204), (status = 403), (status = 404), (status = 422, description = "`on_arrival`")))]
async fn on_arrival(
    State(p): State<Ports>,
    Extension(caller): Extension<Caller>,
    Path((source, series, part)): Path<(String, String, String)>,
    Json(body): Json<OnArrivalIn>,
) -> Response {
    if let Err(r) = manages(&caller, &source) {
        return *r;
    }
    if !matches!(body.on_arrival.as_str(), "schedule" | "arrival") {
        return refuse(StatusCode::UNPROCESSABLE_ENTITY, "on_arrival");
    }
    let at = (source.as_str(), series.as_str(), part.as_str());
    match ops::on_arrival(&p.pool, at, &body.on_arrival).await {
        Ok(()) => {
            audited(&caller, at, Change::Changed).await;
            StatusCode::NO_CONTENT.into_response()
        }
        Err(r) => refused(r),
    }
}

async fn in_use(p: &Ports, source: &str, set: (&str, &str)) -> Result<Vec<String>, Box<Response>> {
    let unavailable = || {
        Box::new(refuse(
            StatusCode::SERVICE_UNAVAILABLE,
            "catalog_unavailable",
        ))
    };
    let catalog = p.catalog.as_ref().ok_or_else(unavailable)?;
    let mappings = catalog.mappings().await.map_err(|e| {
        tracing::warn!(source, "a set: the catalog's mappings: {e}");
        Box::new(refuse(
            StatusCode::SERVICE_UNAVAILABLE,
            "catalog_unavailable",
        ))
    })?;
    Ok(ops::mapped_by(&mappings, source, set))
}

/// Renames a set.
#[utoipa::path(post, path = "/quality/sources/{source}/sets/{series}/{part}/rename",
    operation_id = "quality_rename_set", tag = "files", request_body = RenameIn,
    params(("source" = String, Path), ("series" = String, Path), ("part" = String, Path)),
    responses((status = 204), (status = 403), (status = 404),
        (status = 409, description = "`set_in_use` (`datasets`) or `set_exists`"),
        (status = 422, description = "`name`")))]
async fn rename(
    State(p): State<Ports>,
    Extension(caller): Extension<Caller>,
    Path((source, series, part)): Path<(String, String, String)>,
    Json(body): Json<RenameIn>,
) -> Response {
    if let Err(r) = manages(&caller, &source) {
        return *r;
    }
    if !crate::files::valid_folder(&body.to) {
        return refuse(StatusCode::UNPROCESSABLE_ENTITY, "name");
    }
    let used = match in_use(&p, &source, (&series, &part)).await {
        Ok(u) => u,
        Err(r) => return *r,
    };
    let at = (source.as_str(), series.as_str(), part.as_str());
    match ops::rename(&p.pool, at, &body.to, used).await {
        Ok((s, pt)) => {
            audited(&caller, at, Change::Deleted).await;
            audited(&caller, (&source, &s, &pt), Change::Created).await;
            StatusCode::NO_CONTENT.into_response()
        }
        Err(r) => refused(r),
    }
}

/// Deletes a set and its format.
#[utoipa::path(delete, path = "/quality/sources/{source}/sets/{series}/{part}",
    operation_id = "quality_delete_set", tag = "files",
    params(("source" = String, Path), ("series" = String, Path), ("part" = String, Path)),
    responses((status = 204), (status = 403), (status = 404),
        (status = 409, description = "`set_in_use` (`datasets`)")))]
async fn remove(
    State(p): State<Ports>,
    Extension(caller): Extension<Caller>,
    Path((source, series, part)): Path<(String, String, String)>,
) -> Response {
    if let Err(r) = manages(&caller, &source) {
        return *r;
    }
    let used = match in_use(&p, &source, (&series, &part)).await {
        Ok(u) => u,
        Err(r) => return *r,
    };
    let at = (source.as_str(), series.as_str(), part.as_str());
    match ops::delete(&p.pool, at, used).await {
        Ok(()) => {
            audited(&caller, at, Change::Deleted).await;
            StatusCode::NO_CONTENT.into_response()
        }
        Err(r) => refused(r),
    }
}

/// Converts the set's newest readable file now (its table's sample).
#[utoipa::path(post, path = "/quality/sources/{source}/sets/{series}/{part}/sample",
    operation_id = "quality_sample_set", tag = "files",
    params(("source" = String, Path), ("series" = String, Path), ("part" = String, Path)),
    responses((status = 200, body = SampleOut), (status = 403), (status = 404), (status = 422), (status = 503)))]
async fn sample(
    State(p): State<Ports>,
    Extension(caller): Extension<Caller>,
    Path((source, series, part)): Path<(String, String, String)>,
) -> Response {
    let res = format!("source/{source}");
    if !caller.can(MANAGE, &res) && !caller.can_some(crate::map_api::MANAGE) {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    let (Some(lake), Some(catalog)) = (p.lake.clone(), p.catalog.clone()) else {
        return refuse(StatusCode::SERVICE_UNAVAILABLE, "lake_not_configured");
    };
    let converter = crate::files_convert_run::Converter {
        pool: p.pool.clone(),
        catalog,
        lake,
        spool: crate::files_api::spool_dir(),
        locations: p.locations.clone(),
    };
    match converter.sample(&source, &series, &part).await {
        Ok(file) => Json(SampleOut { file }).into_response(),
        Err(f) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({ "error": f.class, "message": f.message })),
        )
            .into_response(),
    }
}

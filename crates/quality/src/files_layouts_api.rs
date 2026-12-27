//! A files source's layouts (decision 0114, point 7), for the explorer:
//!
//! | Route | Does |
//! |---|---|
//! | `GET /quality/sources/{source}/layouts` | the parts' saved layouts |
//! | `POST /quality/sources/{source}/layouts/detect` | `{folder, name, encoding?, separator?, header?}`: a landed file's first bytes guessed as a layout (the items sent taken as said), each item marked detected with its confidence, the series its name suggests and notes (`no_separator`, `fixed_width`) |
//! | `PUT /quality/sources/{source}/layouts/{series}/{part}` | `{folder, pattern?, layout, detected_from?}`: saved as the person sent it, every item confirmed by them; audited; the source listed again (its catalog remade with the part's table) |
//!
//! Reading asks `quality:ViewSources` on the source; detecting and saving,
//! `quality:ManageSources`. Detection reads the file's first 256 KiB from
//! the lake; nothing of it is logged.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Extension, Json, Router};
use contracts::{AuditEntry, Caller, Change};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use utoipa::{OpenApi, ToSchema};

use crate::files::{self, valid_folder};
use crate::files_api::{is_files_source, refuse, unavailable, LakeFiles};
use crate::files_layouts::{self, Saved, Suggestion, ToSave};
use crate::source_api::{MANAGE, VIEW};

#[derive(Clone)]
pub(crate) struct Api {
    pub(crate) pool: PgPool,
    pub(crate) lake: Option<Arc<dyn LakeFiles>>,
    pub(crate) names: Option<Arc<dyn crate::files::AccountNames>>,
    pub(crate) locations: Option<Arc<dyn crate::files_location::Locations>>,
}

/// The routes.
pub fn routes(pool: PgPool, lake: Option<Arc<dyn LakeFiles>>) -> Router {
    routes_named(pool, lake, None)
}

/// [`routes`], whoever saved a layout named by e-mail.
pub fn routes_named(
    pool: PgPool,
    lake: Option<Arc<dyn LakeFiles>>,
    names: Option<Arc<dyn crate::files::AccountNames>>,
) -> Router {
    routes_located(pool, (lake, None), names)
}

/// [`routes_named`], a layout detected from a file in a source's bucket.
pub fn routes_located(
    pool: PgPool,
    (lake, locations): crate::files_api::Stores,
    names: Option<Arc<dyn crate::files::AccountNames>>,
) -> Router {
    Router::new()
        .route("/quality/sources/{source}/layouts", get(list))
        .route("/quality/sources/{source}/layouts/detect", post(detect))
        .route(
            "/quality/sources/{source}/layouts/preview",
            post(crate::files_layouts_preview::preview),
        )
        .route(
            "/quality/sources/{source}/layouts/{series}/{part}",
            put(save),
        )
        .with_state(Api {
            pool,
            lake,
            names,
            locations,
        })
}

#[derive(Debug, OpenApi)]
#[openapi(
    paths(list, detect, save, crate::files_layouts_preview::preview),
    components(schemas(Saved, Suggestion, DetectIn, Detected, SaveIn,
        crate::files_layouts_preview::PreviewIn, crate::files_layouts_preview::PreviewOut)),
    tags((name = "files", description = "Files landed on a files source (decision 0114)")),
)]
pub struct LayoutsDoc;

/// A file to guess a layout from, and what a person already set (the
/// dialog's header switch reads the file again with it).
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DetectIn {
    pub folder: String,
    pub name: String,
    /// `utf8`, `utf8_bom`, `utf16_le`, `utf16_be` or `windows1252`.
    #[serde(default)]
    #[schema(value_type = Option<String>)]
    pub encoding: Option<quality_files::Encoding>,
    /// One character; empty: one field per line.
    #[serde(default)]
    pub separator: Option<String>,
    /// Whether the first record names the columns.
    #[serde(default)]
    pub header: Option<bool>,
    /// A workbook's sheet to read (its first with values by default).
    #[serde(default)]
    pub sheet: Option<String>,
    /// A workbook's row its table starts at (1-based; guessed by default).
    #[serde(default)]
    pub first_row: Option<u32>,
    /// Read as fixed width: the lines' width as one column, a header or
    /// trailer record when the first or last line is of another width.
    #[serde(default)]
    pub fixed_width: Option<bool>,
}

/// A workbook's sheet, as the layout step lists it.
#[derive(Debug, Serialize, ToSchema)]
pub struct SheetOut {
    pub name: String,
    /// Rows holding a value.
    pub rows: usize,
}

impl DetectIn {
    /// The items sent, as detection takes them; `None`: a separator of
    /// more than one character.
    fn hints(&self) -> Option<quality_files::Hints> {
        let separator = match self.separator.as_deref() {
            None => None,
            Some("") => Some(None),
            Some(s) => {
                let mut cs = s.chars();
                let c = cs.next()?;
                cs.next().is_none().then_some(Some(Some(c)))?
            }
        };
        Some(quality_files::Hints {
            encoding: self.encoding,
            separator,
            header: self.header,
        })
    }
}

/// A guess.
#[derive(Debug, Serialize, ToSchema)]
pub struct Detected {
    pub suggestion: Suggestion,
    /// [`quality_files::Layout`], every item detected with its confidence.
    #[schema(value_type = Object)]
    pub layout: serde_json::Value,
    /// Each column's Trino name, in the layout's order.
    pub columns: Vec<String>,
    /// What the person should know before confirming: `no_separator` (one
    /// column per line) and, beside it, `fixed_width` (fields padded to
    /// fixed positions, not read yet).
    pub notes: Vec<&'static str>,
    /// A workbook's sheets, in its order (empty for a text file).
    pub sheets: Vec<SheetOut>,
}

/// The notes of a guess (see [`Detected::notes`]).
fn notes(layout: &quality_files::Layout, sample: &[u8]) -> Vec<&'static str> {
    if layout.delimiters().0.is_some() || layout.sheet().is_some() {
        return Vec::new();
    }
    let mut out = vec!["no_separator"];
    if quality_files::looks_fixed_width(sample) {
        out.push("fixed_width");
    }
    out
}

/// A layout to save.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SaveIn {
    pub folder: String,
    /// The series' name pattern (`ventas_{yyyy-mm-dd}.csv`); none: every
    /// file of the folder.
    #[serde(default)]
    pub pattern: Option<String>,
    #[schema(value_type = Object)]
    pub layout: serde_json::Value,
    /// The file it was guessed from.
    #[serde(default)]
    pub detected_from: Option<String>,
}

async fn files_source(pool: &PgPool, source: &str) -> Result<(), Box<Response>> {
    match is_files_source(pool, source).await {
        Ok(true) => Ok(()),
        Ok(false) => Err(Box::new(refuse(StatusCode::NOT_FOUND, "not_found"))),
        Err(e) => Err(Box::new(unavailable("source", &e))),
    }
}

/// The parts' saved layouts.
#[utoipa::path(
    get,
    path = "/quality/sources/{source}/layouts",
    operation_id = "quality_list_layouts",
    params(("source" = String, Path, description = "The files source")),
    responses(
        (status = 200, description = "Saved layouts", body = Vec<Saved>),
        (status = 403, description = "May not view the source"),
    ),
    tag = "files",
)]
async fn list(
    State(api): State<Api>,
    Extension(caller): Extension<Caller>,
    Path(source): Path<String>,
) -> Response {
    if !caller.can(VIEW, &format!("source/{source}")) {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    match files_layouts::saved(&api.pool, &source).await {
        Ok(mut s) => {
            let emails = crate::files::emails(api.names.as_deref()).await;
            for one in &mut s {
                one.saved_by_email = emails.get(&one.saved_by).cloned();
            }
            Json(s).into_response()
        }
        Err(e) => unavailable("layouts", &e),
    }
}

/// A landed file's layout, guessed.
#[utoipa::path(
    post,
    path = "/quality/sources/{source}/layouts/detect",
    operation_id = "quality_detect_layout",
    params(("source" = String, Path, description = "The files source")),
    request_body = DetectIn,
    responses(
        (status = 200, description = "The guess", body = Detected),
        (status = 403, description = "May not manage the source"),
        (status = 404, description = "No such files source or file"),
        (status = 415, description = "`file_format_not_supported`: Parquet, an archive or other binary (`format`; `accepted` lists what is read)"),
        (status = 422, description = "`file_unreadable`: not delimited text nor a readable workbook; `separator`: more than one character; `sheet_gone`: no such sheet; `file_limits`: a workbook past its caps"),
    ),
    tag = "files",
)]
async fn detect(
    State(api): State<Api>,
    Extension(caller): Extension<Caller>,
    Path(source): Path<String>,
    Json(body): Json<DetectIn>,
) -> Response {
    if !caller.can(MANAGE, &format!("source/{source}")) {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    if let Err(r) = files_source(&api.pool, &source).await {
        return *r;
    }
    let Some(hints) = body.hints() else {
        return refuse(StatusCode::UNPROCESSABLE_ENTITY, "separator");
    };
    let (lake, key, name, sample) = match read_sample(&api, &source, &body.folder, &body.name).await
    {
        Ok(r) => r,
        Err(r) => return *r,
    };
    if quality_files::sheet::is_workbook(&sample) {
        return detect_sheet(lake.as_ref(), &key, &name, &body).await;
    }
    if let Some(format) = quality_files::binary_format(&sample) {
        let body = serde_json::json!({ "error": "file_format_not_supported",
            "format": format.code(), "accepted": quality_files::ACCEPTED });
        return (StatusCode::UNSUPPORTED_MEDIA_TYPE, Json(body)).into_response();
    }
    let layout = if body.fixed_width == Some(true) {
        quality_files::detect_fixed(&sample, body.encoding)
    } else {
        quality_files::detect_with(&sample, hints)
    };
    let layout = match layout {
        Ok(l) => l,
        Err(code) => return refuse(StatusCode::UNPROCESSABLE_ENTITY, code.code()),
    };
    let columns = files_layouts::column_names(&layout.names());
    Json(Detected {
        suggestion: files_layouts::suggest(&name),
        notes: notes(&layout, &sample),
        layout: serde_json::to_value(&layout).unwrap_or_default(),
        columns,
        sheets: Vec::new(),
    })
    .into_response()
}

/// A landed file's store, its key, its name and its first bytes.
pub(crate) async fn read_sample(
    api: &Api,
    source: &str,
    folder: &str,
    name: &str,
) -> Result<(Arc<dyn LakeFiles>, String, String, Vec<u8>), Box<Response>> {
    let no = |code| Box::new(refuse(StatusCode::NOT_FOUND, code));
    let name = files::listed_name(name).ok_or_else(|| no("file_not_found"))?;
    let raw = crate::files_location::raw_store(
        api.locations.as_ref(),
        api.lake.as_ref(),
        &api.pool,
        source,
    )
    .await;
    let lake = match raw {
        Ok(Some(lake)) => lake,
        Ok(None) => {
            return Err(Box::new(refuse(
                StatusCode::SERVICE_UNAVAILABLE,
                "lake_not_configured",
            )))
        }
        Err(f) => return Err(Box::new(refuse(StatusCode::UNPROCESSABLE_ENTITY, f.code()))),
    };
    let current = match files::current(&api.pool, source, folder, &name).await {
        Ok(Some(sha)) => sha,
        Ok(None) => return Err(no("file_not_found")),
        Err(e) => return Err(Box::new(unavailable("current", &e))),
    };
    let key = match files::key_of(&api.pool, source, folder, &name, &current).await {
        Ok(Some(k)) => k,
        Ok(None) => return Err(no("file_not_found")),
        Err(e) => return Err(Box::new(unavailable("key", &e))),
    };
    match lake
        .head_bytes(&key, quality_files::SAMPLE_BYTES as u64)
        .await
    {
        Ok(Some(b)) => Ok((lake, key, name, b)),
        Ok(None) => Err(no("file_not_found")),
        Err(e) => Err(Box::new(unavailable("lake", &e))),
    }
}

/// A whole landed file (a workbook, at most what the converter reads).
pub(crate) async fn whole(lake: &dyn LakeFiles, key: &str) -> Result<Vec<u8>, Box<Response>> {
    let path = crate::files_api::spool_dir().join(format!("detect-{}", uuid::Uuid::new_v4()));
    let got = lake.get_file(key, &path).await;
    let bytes = match got {
        Ok(true) => tokio::fs::read(&path).await,
        Ok(false) => {
            let _ = tokio::fs::remove_file(&path).await;
            return Err(Box::new(refuse(StatusCode::NOT_FOUND, "file_not_found")));
        }
        Err(e) => {
            let _ = tokio::fs::remove_file(&path).await;
            return Err(Box::new(unavailable("lake", &e)));
        }
    };
    let _ = tokio::fs::remove_file(&path).await;
    bytes.map_err(|e| Box::new(unavailable("spool", &e)))
}

/// A workbook's layout guessed (decision 0114, Phase 2): the whole file
/// read (at most `MAX_WORKBOOK`), its sheets listed, the one asked for (or
/// the first with values) guessed as a text file is.
async fn detect_sheet(lake: &dyn LakeFiles, key: &str, name: &str, body: &DetectIn) -> Response {
    use quality_files::sheet;
    let bytes = match whole(lake, key).await {
        Ok(b) => b,
        Err(r) => return *r,
    };
    let (asked, hints) = (
        body.sheet.clone(),
        sheet::SheetHints {
            first_row: body.first_row,
            header: body.header,
        },
    );
    let guessed = tokio::task::spawn_blocking(move || {
        let listed = sheet::sheets(&bytes)?;
        let chosen = asked
            .or_else(|| listed.iter().find(|s| s.rows > 0).map(|s| s.name.clone()))
            .ok_or(quality_files::LayoutCode::FileUnreadable)?;
        let read = sheet::read(&bytes, &chosen)?.ok_or(quality_files::LayoutCode::SheetGone)?;
        Ok::<_, quality_files::LayoutCode>((listed, sheet::detect(&read, hints)?))
    })
    .await;
    let (listed, layout) = match guessed {
        Ok(Ok(g)) => g,
        Ok(Err(code)) => return refuse(StatusCode::UNPROCESSABLE_ENTITY, code.code()),
        Err(e) => return unavailable("detect", &e),
    };
    let mut suggestion = files_layouts::suggest(name);
    if let Some(s) = layout.sheet() {
        suggestion.part = files_layouts::part_of_sheet(s);
    }
    Json(Detected {
        suggestion,
        notes: Vec::new(),
        columns: files_layouts::column_names(&layout.names()),
        layout: serde_json::to_value(&layout).unwrap_or_default(),
        sheets: listed
            .into_iter()
            .map(|s| SheetOut {
                name: s.name,
                rows: s.rows,
            })
            .collect(),
    })
    .into_response()
}

/// Saves a part's layout, confirmed by whoever saves it.
#[utoipa::path(
    put,
    path = "/quality/sources/{source}/layouts/{series}/{part}",
    operation_id = "quality_save_layout",
    params(
        ("source" = String, Path, description = "The files source"),
        ("series" = String, Path, description = "The series (Trino's schema)"),
        ("part" = String, Path, description = "The part (Trino's table)"),
    ),
    request_body = SaveIn,
    responses(
        (status = 200, description = "Saved", body = Saved),
        (status = 403, description = "May not manage the source"),
        (status = 404, description = "No such files source"),
        (status = 422, description = "`layout`, `layout_columns`, `layout_column_names`, `pattern`, `name`"),
    ),
    tag = "files",
)]
async fn save(
    State(api): State<Api>,
    Extension(caller): Extension<Caller>,
    Path((source, series, part)): Path<(String, String, String)>,
    Json(body): Json<SaveIn>,
) -> Response {
    if !caller.can(MANAGE, &format!("source/{source}")) {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    if let Err(r) = files_source(&api.pool, &source).await {
        return *r;
    }
    if ![&series, &part, &body.folder]
        .iter()
        .all(|n| valid_folder(n))
    {
        return refuse(StatusCode::UNPROCESSABLE_ENTITY, "name");
    }
    let pattern = body
        .pattern
        .as_deref()
        .filter(|p| !p.trim().is_empty())
        .map(|p| unicode_normalization::UnicodeNormalization::nfc(p).collect::<String>());
    let pattern = pattern.as_deref();
    if pattern.is_some_and(|p| quality_files::NamePattern::parse(p).is_none()) {
        return refuse(StatusCode::UNPROCESSABLE_ENTITY, "pattern");
    }
    let Ok(mut layout) = serde_json::from_value::<quality_files::Layout>(body.layout) else {
        return refuse(StatusCode::UNPROCESSABLE_ENTITY, "layout");
    };
    if let Some(code) = files_layouts::invalid(&layout) {
        return refuse(StatusCode::UNPROCESSABLE_ENTITY, code);
    }
    layout.confirm_all(&caller.account, &chrono::Utc::now().to_rfc3339());
    let to_save = ToSave {
        source: &source,
        series: &series,
        part: &part,
        folder: &body.folder,
        pattern,
        layout: &layout,
        detected_from: body.detected_from.as_deref(),
        saved_by: &caller.account,
    };
    if let Err(r) = store(&api.pool, &caller, &to_save).await {
        return *r;
    }
    tracing::info!(source, series, part, folder = body.folder, "a layout saved");
    recheck(&api, &source, (&series, &part));
    match files_layouts::saved(&api.pool, &source).await {
        Ok(all) => match all
            .into_iter()
            .find(|s| s.series == series && s.part == part)
        {
            Some(mut s) => {
                let emails = crate::files::emails(api.names.as_deref()).await;
                s.saved_by_email = emails.get(&s.saved_by).cloned();
                Json(s).into_response()
            }
            None => refuse(StatusCode::NOT_FOUND, "not_found"),
        },
        Err(e) => unavailable("layouts", &e),
    }
}

/// A set's files judged again under its new format, in the background:
/// the page shows their verdicts without waiting for a listing (a file
/// still changed is not logged again).
fn recheck(api: &Api, source: &str, (series, part): (&str, &str)) {
    let (pool, src, lake, locations) = (
        api.pool.clone(),
        source.to_string(),
        api.lake.clone(),
        api.locations.clone(),
    );
    let set = (series.to_string(), part.to_string());
    tokio::spawn(async move {
        let store =
            crate::files_location::raw_store(locations.as_ref(), lake.as_ref(), &pool, &src)
                .await
                .ok()
                .flatten();
        let Some(store) = store else { return };
        let only = Some((set.0.as_str(), set.1.as_str()));
        if let Err(e) =
            crate::files_sets::check_pending(&pool, &src, store.as_ref(), only, 200).await
        {
            tracing::warn!(source = src, "a set's files checked again: {e}");
        }
    });
}

/// The set's newest version, whether a file of it was converted already.
async fn before(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    (source, series, part): (&str, &str, &str),
) -> Result<(Option<(i32, serde_json::Value, String)>, bool), sqlx::Error> {
    let newest: Option<(i32, serde_json::Value, String)> = sqlx::query_as(
        "SELECT version, layout, fingerprint FROM quality.source_file_layout_versions
          WHERE source = $1 AND series = $2 AND part = $3 ORDER BY version DESC LIMIT 1",
    )
    .bind(source)
    .bind(series)
    .bind(part)
    .fetch_optional(&mut **tx)
    .await?;
    let converted: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM quality.file_conversions
                         WHERE source = $1 AND series = $2 AND part = $3)",
    )
    .bind(source)
    .bind(series)
    .bind(part)
    .fetch_one(&mut **tx)
    .await?;
    Ok((newest, converted))
}

/// The set's table with `layout` as its newest version: its columns and
/// read items, then the columns only older versions have (older files
/// still read them).
fn widened(layout: &quality_files::Layout, older: &serde_json::Value) -> quality_files::Layout {
    let mut out = layout.clone();
    if let Ok(old) = serde_json::from_value::<quality_files::Layout>(older.clone()) {
        for c in old.columns {
            if !out.columns.iter().any(|n| n.name == c.name) {
                out.columns.push(c);
            }
        }
    }
    out
}

/// Saves it, audits it and lists the source again, together. Once a file
/// of the set was converted, a changed format is a new version (older
/// files keep theirs, files whose structure changed are judged again);
/// before that, it is the set's only version, as when first saved.
async fn store(pool: &PgPool, caller: &Caller, s: &ToSave<'_>) -> Result<(), Box<Response>> {
    let failed = |e: sqlx::Error| Box::new(unavailable("save", &e));
    let mut tx = pool.begin().await.map_err(failed)?;
    let set = (s.source, s.series, s.part);
    let (newest, converted) = before(&mut tx, set).await.map_err(failed)?;
    let after = serde_json::to_value(s.layout).unwrap_or_default();
    let changed = crate::files_layout_diff::changed(newest.as_ref().map(|n| &n.1), &after);
    let fingerprint = crate::files::layout_fingerprint(s.layout);
    let keep = newest.as_ref().filter(|n| converted && n.2 != fingerprint);
    let replaced = files_layouts::save(&mut tx, s).await.map_err(failed)?;
    let version = if let Some((n, older, _)) = keep {
        let table = widened(s.layout, older);
        let next = n + 1;
        crate::files_sets::add_version(&mut tx, set, next, s.layout, (s.detected_from, s.saved_by))
            .await
            .map_err(failed)?;
        sqlx::query(
            "UPDATE quality.source_file_layouts SET layout = $4, fingerprint = $5
              WHERE source = $1 AND series = $2 AND part = $3",
        )
        .bind(s.source)
        .bind(s.series)
        .bind(s.part)
        .bind(sqlx::types::Json(&table))
        .bind(crate::files::layout_fingerprint(&table))
        .execute(&mut *tx)
        .await
        .map_err(failed)?;
        sqlx::query(
            "DELETE FROM quality.file_checks
              WHERE source = $1 AND series = $2 AND part = $3 AND state = 'changed'",
        )
        .bind(s.source)
        .bind(s.series)
        .bind(s.part)
        .execute(&mut *tx)
        .await
        .map_err(failed)?;
        next
    } else if newest
        .as_ref()
        .is_some_and(|n| converted && n.2 == fingerprint)
    {
        newest.as_ref().map_or(1, |n| n.0)
    } else {
        crate::files_sets::reset_versions(&mut tx, set, s.layout, (s.detected_from, s.saved_by))
            .await
            .map_err(failed)?;
        newest.as_ref().map_or(1, |n| n.0 + 1)
    };
    sqlx::query(
        "INSERT INTO quality.layout_changes
            (source, series, part, version, new_version, changed, saved_by)
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(s.source)
    .bind(s.series)
    .bind(s.part)
    .bind(version)
    .bind(keep.is_some())
    .bind(sqlx::types::Json(&changed))
    .bind(s.saved_by)
    .execute(&mut *tx)
    .await
    .map_err(failed)?;
    crate::source_tables::queue(&mut tx, s.source)
        .await
        .map_err(failed)?;
    let entry = AuditEntry {
        action: MANAGE,
        resource: format!(
            "source/{}/layout/{}/{}/v{version}",
            s.source, s.series, s.part
        ),
        change: if replaced {
            Change::Changed
        } else {
            Change::Created
        },
    };
    caller
        .audit(entry)
        .await
        .map_err(|e| Box::new(unavailable("audit", &e)))?;
    tx.commit().await.map_err(failed)
}

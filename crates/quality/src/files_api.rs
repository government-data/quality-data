//! Files landing on a files source (decision 0114, point 4), for people and
//! for an entity's ETL through a core service account's token (the caller's
//! `service_account`, its ceiling already in what it may do):
//!
//! | Route | Does |
//! |---|---|
//! | `PUT /quality/sources/{source}/files/{folder}/{name}[?replace=true]` | streams the body (at most 2 GiB) to the lake, its SHA-256 recorded; `201` landed, `200` the same content was there, `409 file_exists` other content under the name unless `replace=true` |
//! | `GET /quality/sources/{source}/files` | the files landed, newest first |
//!
//! Landing asks `quality:LandFiles` on `source/<name>`; listing,
//! `quality:ViewSources`. A landing is audited (`quality:LandFiles` on
//! `source/<s>/file/<folder>/<name>`, created when new, changed when it
//! replaces a file: a correction for the next cut) after the lake has it,
//! and the request fails if the audit does not take it. Neither the body
//! nor the `Authorization` header is logged.

use std::path::{Path as FsPath, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, put};
use axum::{Extension, Json, Router};
use contracts::{AuditEntry, Caller, Change};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tokio::io::AsyncWriteExt;
use utoipa::{OpenApi, ToSchema};

use crate::files::{self, Arrival, Landed, LandedFile, LAND, MAX_FILE};
use crate::source_api::VIEW;

/// The lake's objects as the files need them: written once from a file
/// on disk, their first bytes, and copied to disk (the server's adapter:
/// credentials from the core for the module's own prefix).
#[async_trait]
pub trait LakeFiles: Send + Sync {
    /// Writes the file at `path` (`size` bytes, of SHA-256 `sha256`) to
    /// `key` unless an object is there: `true` written, `false` there.
    async fn put_file(
        &self,
        key: &str,
        path: &FsPath,
        size: u64,
        sha256: &str,
    ) -> Result<bool, String>;
    /// The first `len` bytes of `key` (all of a shorter one); `None` if
    /// there is no such object.
    async fn head_bytes(&self, key: &str, len: u64) -> Result<Option<Vec<u8>>, String>;
    /// Copies `key` to the file at `path`; `false` if there is no such
    /// object.
    async fn get_file(&self, key: &str, path: &FsPath) -> Result<bool, String>;
    /// The keys under `prefix`, a page at a time from `after` (a listing's
    /// continuation), with where the next page starts. A deleted files
    /// source's objects are found so.
    async fn list_under(
        &self,
        prefix: &str,
        after: Option<&str>,
    ) -> Result<(Vec<String>, Option<String>), String> {
        let _ = (prefix, after);
        Err("the lake: listing not available".into())
    }
    /// Removes `key` (none there: done).
    async fn delete(&self, key: &str) -> Result<(), String> {
        let _ = key;
        Err("the lake: removal not available".into())
    }
    /// The objects right under `prefix` with their size, ETag and time,
    /// and the folders below it, a page at a time from `after` (a files
    /// source's bucket, decision 0114, amendment of 2026-12-22).
    async fn list_objects(&self, prefix: &str, after: Option<&str>) -> Result<ObjectPage, String> {
        let _ = (prefix, after);
        Err("the store: listing not available".into())
    }
}

/// A page of a bucket's listing, one level under a prefix.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ObjectPage {
    pub objects: Vec<quality_files::location::Listed>,
    /// The folders right under the prefix (their full prefixes).
    pub folders: Vec<String>,
    /// Where the next page starts.
    pub next: Option<String>,
}

/// Where uploads are written while their SHA-256 is computed, before the
/// lake takes them: `QUALITY_SPOOL_DIR`, else the system's temporary
/// folder.
pub fn spool_dir() -> PathBuf {
    std::env::var_os("QUALITY_SPOOL_DIR")
        .filter(|v| !v.is_empty())
        .map_or_else(std::env::temp_dir, PathBuf::from)
}

#[derive(Clone)]
struct FilesApi {
    pool: PgPool,
    lake: Option<Arc<dyn LakeFiles>>,
    /// The largest file taken: [`MAX_FILE`] but in tests.
    max: u64,
    /// Who landed a file, named by e-mail.
    names: Option<Arc<dyn files::AccountNames>>,
}

/// The module's lake objects and the adapter to files sources' buckets.
pub type Stores = (
    Option<Arc<dyn LakeFiles>>,
    Option<Arc<dyn crate::files_location::Locations>>,
);

/// The routes; without the lake's objects a landing is `503`.
pub fn routes(pool: PgPool, lake: Option<Arc<dyn LakeFiles>>) -> Router {
    routes_named(pool, lake, None)
}

/// [`routes`], whoever landed a file or saved a layout named by e-mail.
pub fn routes_named(
    pool: PgPool,
    lake: Option<Arc<dyn LakeFiles>>,
    names: Option<Arc<dyn files::AccountNames>>,
) -> Router {
    routes_with(pool, (lake, None), MAX_FILE, names)
}

/// [`routes_named`], with the adapter to files sources' buckets (a
/// layout detected from a file there).
pub fn routes_full(
    pool: PgPool,
    stores: Stores,
    names: Option<Arc<dyn files::AccountNames>>,
) -> Router {
    routes_with(pool, stores, MAX_FILE, names)
}

/// The routes, taking files of at most `max` bytes (tests).
pub fn routes_capped(
    pool: PgPool,
    lake: Option<Arc<dyn LakeFiles>>,
    max: u64,
    names: Option<Arc<dyn files::AccountNames>>,
) -> Router {
    routes_with(pool, (lake, None), max, names)
}

fn routes_with(
    pool: PgPool,
    (lake, locations): Stores,
    max: u64,
    names: Option<Arc<dyn files::AccountNames>>,
) -> Router {
    Router::new()
        .route("/quality/sources/{source}/files/{folder}/{name}", put(land))
        .route("/quality/sources/{source}/files", get(list))
        .layer(axum::extract::DefaultBodyLimit::disable())
        .with_state(FilesApi {
            pool: pool.clone(),
            lake: lake.clone(),
            max,
            names: names.clone(),
        })
        .merge(crate::files_layouts_api::routes_located(
            pool.clone(),
            (lake, locations),
            names,
        ))
        .merge(crate::files_cut_api::routes(pool))
}

#[derive(Debug, OpenApi)]
#[openapi(
    paths(land, list),
    components(schemas(LandedFile, LandedOut, FilesRefusal)),
    tags((name = "files", description = "Files landed on a files source (decision 0114)")),
)]
pub struct FilesDoc;

/// A landing's answer.
#[derive(Debug, Serialize, ToSchema)]
pub struct LandedOut {
    pub folder: String,
    pub name: String,
    pub sha256: String,
    pub size: u64,
    /// `landed`, `replaced` or `unchanged`.
    pub outcome: &'static str,
}

/// A refusal: its code, and for `file_format_not_supported` the format
/// the file's content is (`parquet`, `zip`, `gzip`, `7z`, `rar`, `pdf`,
/// `binary`) and what is accepted (`csv`, `tsv`, `txt`, `xlsx`, `xls`,
/// `ods`).
#[derive(Debug, Serialize, ToSchema)]
pub struct FilesRefusal {
    pub error: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accepted: Option<Vec<String>>,
}

/// `?replace=true`.
#[derive(Debug, Default, Deserialize)]
pub struct Replace {
    #[serde(default)]
    pub replace: bool,
}

pub(crate) fn refuse(status: StatusCode, code: &str) -> Response {
    (status, Json(json!({ "error": code }))).into_response()
}

pub(crate) fn unavailable(what: &str, e: &dyn std::fmt::Display) -> Response {
    tracing::warn!(error = %e, "files: {what}");
    refuse(StatusCode::SERVICE_UNAVAILABLE, "unavailable")
}

/// Whether `source` is a saved files source.
pub(crate) async fn is_files_source(pool: &PgPool, source: &str) -> Result<bool, sqlx::Error> {
    let driver = crate::source_store::driver_of(pool, source).await?;
    Ok(driver.as_deref() == Some(crate::source::FILES.id))
}

/// Lands a file on a files source.
#[utoipa::path(
    put,
    path = "/quality/sources/{source}/files/{folder}/{name}",
    operation_id = "quality_land_file",
    params(
        ("source" = String, Path, description = "The files source"),
        ("folder" = String, Path, description = "Its landing folder"),
        ("name" = String, Path, description = "The file's name"),
        ("replace" = Option<bool>, Query, description = "Replace other content under the name"),
    ),
    request_body(content = Vec<u8>, content_type = "application/octet-stream"),
    responses(
        (status = 201, description = "Landed", body = LandedOut),
        (status = 200, description = "The same content was there", body = LandedOut),
        (status = 403, description = "May not land files on the source"),
        (status = 404, description = "No such files source"),
        (status = 409, description = "file_exists: other content under the name; location_read_only: the source's files are in a bucket, not uploaded", body = FilesRefusal),
        (status = 413, description = "file_too_large: over 2 GiB", body = FilesRefusal),
        (status = 415, description = "file_format_not_supported: by its content, neither delimited text nor a workbook (Parquet, an archive, other binary); `format` names it, `accepted` lists what is read", body = FilesRefusal),
        (status = 422, description = "file_name: not a name a file may have", body = FilesRefusal),
    ),
    tag = "files",
)]
async fn land(
    State(api): State<FilesApi>,
    Extension(caller): Extension<Caller>,
    Path((source, folder, raw_name)): Path<(String, String, String)>,
    Query(q): Query<Replace>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if !caller.can(LAND, &format!("source/{source}")) {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    match is_files_source(&api.pool, &source).await {
        Ok(true) => {}
        Ok(false) => return refuse(StatusCode::NOT_FOUND, "not_found"),
        Err(e) => return unavailable("source", &e),
    }
    // Quality never writes into a bucket it does not own (decision 0114,
    // amendment of 2026-12-22): a source over a bucket is filled there.
    match crate::files_location::location_of(&api.pool, &source).await {
        Ok(l) if l.takes_uploads() => {}
        Ok(_) => return refuse(StatusCode::CONFLICT, "location_read_only"),
        Err(e) => return unavailable("source", &e),
    }
    let Some(name) = files::file_name(&raw_name).filter(|_| files::valid_folder(&folder)) else {
        return refuse(StatusCode::UNPROCESSABLE_ENTITY, "file_name");
    };
    let declared = headers
        .get(axum::http::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    if declared.is_some_and(|n| n > api.max) {
        return refuse(StatusCode::PAYLOAD_TOO_LARGE, "file_too_large");
    }
    let Some(lake) = api.lake.clone() else {
        return refuse(StatusCode::SERVICE_UNAVAILABLE, "lake_not_configured");
    };
    let spooled = match spool(body, &spool_dir(), api.max).await {
        Ok(s) => s,
        Err(Spool::TooLarge) => return refuse(StatusCode::PAYLOAD_TOO_LARGE, "file_too_large"),
        Err(Spool::Failed(e)) => return unavailable("spool", &e),
    };
    if let Some(format) = quality_files::binary_format(&spooled.head).filter(|f| !f.is_workbook()) {
        let _ = tokio::fs::remove_file(&spooled.path).await;
        tracing::info!(
            source,
            folder,
            file = name,
            format = format.code(),
            "a file refused: neither delimited text nor a workbook"
        );
        let body = json!({ "error": "file_format_not_supported", "format": format.code(),
                           "accepted": quality_files::ACCEPTED });
        return (StatusCode::UNSUPPORTED_MEDIA_TYPE, Json(body)).into_response();
    }
    let out = land_spooled(&api, &caller, &lake, (&source, &folder, &name), &spooled, q).await;
    let _ = tokio::fs::remove_file(&spooled.path).await;
    out
}

async fn land_spooled(
    api: &FilesApi,
    caller: &Caller,
    lake: &Arc<dyn LakeFiles>,
    (source, folder, name): (&str, &str, &str),
    spooled: &Spooled,
    q: Replace,
) -> Response {
    let current = match files::current(&api.pool, source, folder, name).await {
        Ok(c) => c,
        Err(e) => return unavailable("current", &e),
    };
    let out = |status, outcome| {
        let body = LandedOut {
            folder: folder.into(),
            name: name.into(),
            sha256: spooled.sha256.clone(),
            size: spooled.size,
            outcome,
        };
        (status, Json(body)).into_response()
    };
    let replaces = match files::arrival(current.as_deref(), &spooled.sha256) {
        Arrival::Same => return out(StatusCode::OK, "unchanged"),
        Arrival::Other if !q.replace => return refuse(StatusCode::CONFLICT, "file_exists"),
        Arrival::Other => true,
        Arrival::New => false,
    };
    let at = chrono::Utc::now();
    let key = files::raw_key(source, folder, name, &spooled.sha256, at);
    if let Err(e) = lake
        .put_file(&key, &spooled.path, spooled.size, &spooled.sha256)
        .await
    {
        return unavailable("lake", &e);
    }
    let entry = AuditEntry {
        action: LAND,
        resource: format!("source/{source}/file/{folder}/{name}"),
        change: if replaces {
            Change::Changed
        } else {
            Change::Created
        },
    };
    if let Err(e) = caller.audit(entry).await {
        return unavailable("audit", &e);
    }
    let landed = Landed {
        source,
        folder,
        name,
        sha256: &spooled.sha256,
        size: spooled.size,
        key: &key,
        landed_by: &caller.account,
        service_account: caller.service_account.as_deref(),
        landed_at: at,
    };
    if let Err(e) = files::record(&api.pool, &landed).await {
        return unavailable("record", &e);
    }
    let event = if replaces {
        "file_replaced"
    } else {
        "file_landed"
    };
    tracing::info!(
        source,
        folder,
        file = name,
        file_sha256 = %spooled.sha256,
        bytes = spooled.size,
        service_account = caller.service_account.as_deref().unwrap_or(""),
        event,
        "a file landed"
    );
    crate::files_metrics::landed(source);
    // Checked against its set's format at once, in the background: the
    // answer stays 201, the file is marked on the source's page (and a
    // changed structure logged) before any cut.
    let (pool, src, store) = (api.pool.clone(), source.to_string(), lake.clone());
    tokio::spawn(async move {
        if let Err(e) =
            crate::files_sets::check_pending(&pool, &src, store.as_ref(), None, 50).await
        {
            tracing::warn!(source = src, "checking a landed file: {e}");
        }
    });
    if replaces {
        out(StatusCode::CREATED, "replaced")
    } else {
        out(StatusCode::CREATED, "landed")
    }
}

/// A body written to disk, with its size, SHA-256 and first bytes (up to
/// [`quality_files::SNIFF_BYTES`], what it is told by).
#[derive(Debug)]
pub struct Spooled {
    pub path: PathBuf,
    pub size: u64,
    pub sha256: String,
    pub head: Vec<u8>,
}

/// Why a body was not spooled.
#[derive(Debug)]
pub enum Spool {
    /// Past the largest file taken.
    TooLarge,
    Failed(String),
}

/// Writes `body` to a new file in `dir`, hashing it; past `max` bytes
/// the file is removed and the body refused.
pub async fn spool(body: Body, dir: &FsPath, max: u64) -> Result<Spooled, Spool> {
    let path = dir.join(format!("landing-{}.part", uuid::Uuid::new_v4()));
    let failed = |e: std::io::Error| Spool::Failed(e.to_string());
    let mut file = tokio::fs::File::create(&path).await.map_err(failed)?;
    let (mut size, mut hash, mut head) = (0u64, Sha256::new(), Vec::new());
    let mut stream = body.into_data_stream();
    let result = async {
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| Spool::Failed(e.to_string()))?;
            size += chunk.len() as u64;
            if size > max {
                return Err(Spool::TooLarge);
            }
            hash.update(&chunk);
            let room = quality_files::SNIFF_BYTES.saturating_sub(head.len());
            head.extend_from_slice(&chunk[..room.min(chunk.len())]);
            file.write_all(&chunk).await.map_err(failed)?;
        }
        file.flush().await.map_err(failed)
    }
    .await;
    if let Err(e) = result {
        let _ = tokio::fs::remove_file(&path).await;
        return Err(e);
    }
    Ok(Spooled {
        path,
        size,
        sha256: format!("{:x}", hash.finalize()),
        head,
    })
}

/// The files landed on a source.
#[utoipa::path(
    get,
    path = "/quality/sources/{source}/files",
    operation_id = "quality_list_files",
    params(("source" = String, Path, description = "The files source")),
    responses(
        (status = 200, description = "The files landed, newest first", body = Vec<LandedFile>),
        (status = 403, description = "May not view the source"),
    ),
    tag = "files",
)]
async fn list(
    State(api): State<FilesApi>,
    Extension(caller): Extension<Caller>,
    Path(source): Path<String>,
) -> Response {
    if !caller.can(VIEW, &format!("source/{source}")) {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    match files::list(&api.pool, &source).await {
        Ok(mut f) => {
            let emails = files::emails(api.names.as_deref()).await;
            for one in &mut f {
                one.landed_by_email = emails.get(&one.landed_by).cloned();
            }
            Json(f).into_response()
        }
        Err(e) => unavailable("list", &e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_body_is_spooled_with_its_size_and_sha256() {
        let dir = std::env::temp_dir();
        let s = spool(Body::from("a;b\n1;2\n"), &dir, 100).await.unwrap();
        assert!(matches!(
            spool(Body::from("a;b\n1;2\n"), &dir, 4).await,
            Err(Spool::TooLarge)
        ));
        assert_eq!(s.size, 8);
        assert_eq!(s.head, b"a;b\n1;2\n");
        assert_eq!(
            s.sha256,
            format!("{:x}", Sha256::digest(b"a;b\n1;2\n".as_slice()))
        );
        assert_eq!(tokio::fs::read(&s.path).await.unwrap(), b"a;b\n1;2\n");
        tokio::fs::remove_file(&s.path).await.unwrap();
    }
}

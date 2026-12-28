//! "Cambios por exportar" (decision 0111, point 6), in the module's
//! `user_router`:
//!
//! | Call | Needs, on each dataset |
//! | --- | --- |
//! | `GET /quality/configuration/changes` | `quality:ViewRules` (others left out) |
//! | `GET /quality/configuration/exports?datasets=a,b&sources=s` | `quality:ManageDatasets` and `quality:ViewRules`; a source's `quality:ManageSources` |
//!
//! A source the release declared whose `monitoring:` (decision 0115) was
//! edited here since is listed too (for `quality:ViewSources` on it) and
//! exported as the release's `catalog/sources/<s>.yaml` with that section
//! written again; recorded as `source:<s>`. A files source's layouts saved
//! here unlike the release's declared ones go with it, one
//! `catalog/sources/<s>/layouts/<series>.yaml` per series
//! ([`crate::config_export_layouts`]).
//! A dataset whose files came from the newest applied configuration
//! release and changed on `main` since is listed with its files; an export
//! downloads a `.zip`: the changed files as `main` has them at their
//! repository paths, `changes.patch` against the release's files, and
//! `export.json`. What left is recorded (`quality.config_exports`: files
//! and their sha256, never the text) and audited once per dataset.

use std::sync::Arc;

use axum::extract::{Query, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Extension, Json, Router};
use contracts::{AuditEntry, Caller, Change};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::config_export::{changed, sha256, source_change, unified_diff, zip, FileChange};
use crate::config_release::flow::ReleaseCatalog;
use crate::config_release::{Record, ReleaseStore};
use crate::draft_api::{MANAGE, VIEW};
use crate::refusal::refuse;

/// A removed file's mark in an export's record.
const REMOVED: &str = "removed";

#[derive(Clone)]
struct Api {
    catalog: Arc<dyn ReleaseCatalog>,
    store: ReleaseStore,
}

/// The routes.
pub fn routes(catalog: Arc<dyn ReleaseCatalog>, store: ReleaseStore) -> Router {
    Router::new()
        .route("/quality/configuration/changes", get(list))
        .route("/quality/configuration/exports", get(export))
        .with_state(Api { catalog, store })
}

fn unavailable(why: &str) -> Response {
    tracing::error!("configuration export: {why}");
    refuse(StatusCode::SERVICE_UNAVAILABLE, "catalog_unavailable")
}

fn views(caller: &Caller, dataset: &str) -> bool {
    caller.can(VIEW, &format!("catalog/{dataset}"))
}

fn manages(caller: &Caller, dataset: &str) -> bool {
    views(caller, dataset) && caller.can(MANAGE, &format!("dataset/{dataset}"))
}

/// `dataset`'s files changed on `main` since `release`.
async fn changes_of(api: &Api, release: &Record, dataset: &str) -> Result<Vec<FileChange>, String> {
    let Some(upstream) = release.upstream_commit.as_deref() else {
        return Ok(Vec::new());
    };
    let base = api.catalog.files_at_commit(upstream, dataset).await?;
    let main = api.catalog.files_at("main", dataset).await?;
    Ok(changed(dataset, base.as_ref(), main.as_ref()))
}

/// How a source's export is recorded among the datasets'.
fn source_key(source: &str) -> String {
    format!("source:{source}")
}

fn views_source(caller: &Caller, source: &str) -> bool {
    caller.can(crate::source_api::VIEW, &format!("source/{source}"))
}

fn manages_source(caller: &Caller, source: &str) -> bool {
    caller.can(crate::source_api::MANAGE, &format!("source/{source}"))
}

/// `source`'s file, if its `monitoring:` changed on `main` since `release`
/// (the release's text `yaml`).
async fn source_changes_of(
    api: &Api,
    release: &Record,
    source: &str,
    yaml: &str,
) -> Result<Vec<FileChange>, String> {
    let Some(upstream) = release.upstream_commit.as_deref() else {
        return Ok(Vec::new());
    };
    let base = api.catalog.source_document_at(upstream, source).await?;
    let main = api.catalog.source_document_at("main", source).await?;
    Ok(
        source_change(source, Some(yaml), base.as_deref(), main.as_deref())
            .into_iter()
            .collect(),
    )
}

/// Whether every changed file is on `main` as it was last exported.
async fn already_exported(api: &Api, dataset: &str, files: &[FileChange]) -> Result<bool, String> {
    let exported = api
        .store
        .exported(dataset)
        .await
        .map_err(|e| e.to_string())?;
    Ok(files.iter().all(|f| {
        let now = f
            .after
            .as_deref()
            .map_or_else(|| REMOVED.to_string(), sha256);
        exported.get(&f.path) == Some(&now)
    }))
}

/// The datasets with changes to export the caller may see.
async fn list(State(api): State<Api>, Extension(caller): Extension<Caller>) -> Response {
    let release = match api.store.last_applied().await {
        Ok(Some(r)) => r,
        Ok(None) => {
            return Json(json!({ "release": null, "datasets": [], "sources": [] })).into_response()
        }
        Err(e) => return unavailable(&e.to_string()),
    };
    let mut out = Vec::new();
    for dataset in release.datasets.iter().filter(|d| views(&caller, d)) {
        let files = match changes_of(&api, &release, dataset).await {
            Ok(f) if f.is_empty() => continue,
            Ok(f) => f,
            Err(e) => return unavailable(&e),
        };
        let exported = match already_exported(&api, dataset, &files).await {
            Ok(e) => e,
            Err(e) => return unavailable(&e),
        };
        let last = match api.store.last_export(dataset).await {
            Ok(l) => l.map(|(at, by)| json!({ "at": at, "by": by })),
            Err(e) => return unavailable(&e.to_string()),
        };
        out.push(json!({
            "dataset": dataset,
            "files": files,
            "exported": exported,
            "last_export": last,
            "may_export": manages(&caller, dataset),
        }));
    }
    let sources = match listed_sources(&api, &caller, &release).await {
        Ok(s) => s,
        Err(e) => return unavailable(&e),
    };
    Json(json!({ "release": release.version, "datasets": out, "sources": sources })).into_response()
}

/// A source's changes to export: its document's (`monitoring:`, the
/// dashboard's tables) when the release carries it, then its layouts'.
async fn all_source_changes(
    api: &Api,
    release: &Record,
    source: &str,
    yaml: Option<&String>,
) -> Result<Vec<FileChange>, String> {
    let mut files = match yaml {
        Some(yaml) => source_changes_of(api, release, source, yaml).await?,
        None => Vec::new(),
    };
    files.extend(
        crate::config_export_layouts::of_source(api.store.pool(), source)
            .await
            .map_err(|e| e.to_string())?,
    );
    Ok(files)
}

/// The sources a release carries or declared layouts for.
async fn release_sources(
    api: &Api,
    release: &Record,
) -> Result<std::collections::BTreeMap<String, Option<String>>, String> {
    let mut out: std::collections::BTreeMap<String, Option<String>> = api
        .store
        .sources(&release.version)
        .await
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|(s, y)| (s, Some(y)))
        .collect();
    for s in crate::config_export_layouts::sources(api.store.pool())
        .await
        .map_err(|e| e.to_string())?
    {
        out.entry(s).or_insert(None);
    }
    Ok(out)
}

/// The release's sources with a `monitoring:` or layouts to export the
/// caller may see.
async fn listed_sources(
    api: &Api,
    caller: &Caller,
    release: &Record,
) -> Result<Vec<Value>, String> {
    let all = release_sources(api, release).await?;
    let mut out = Vec::new();
    for (source, yaml) in all.iter().filter(|(s, _)| views_source(caller, s)) {
        let files = all_source_changes(api, release, source, yaml.as_ref()).await?;
        if files.is_empty() {
            continue;
        }
        let key = source_key(source);
        let exported = already_exported(api, &key, &files).await?;
        let last = api
            .store
            .last_export(&key)
            .await
            .map_err(|e| e.to_string())?
            .map(|(at, by)| json!({ "at": at, "by": by }));
        out.push(json!({
            "source": source,
            "files": files,
            "exported": exported,
            "last_export": last,
            "may_export": manages_source(caller, source),
        }));
    }
    Ok(out)
}

#[derive(Deserialize)]
struct ExportQuery {
    /// Comma-separated dataset names.
    #[serde(default)]
    datasets: String,
    /// Comma-separated source names (their `monitoring:`).
    #[serde(default)]
    sources: String,
}

/// A comma-separated list, trimmed, sorted, without repeats.
fn names(list: &str) -> Vec<String> {
    let mut out: Vec<String> = list
        .split(',')
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .map(str::to_string)
        .collect();
    out.sort();
    out.dedup();
    out
}

/// The export's `.zip` of `changes` `(dataset, files)`.
fn archive(
    release: &Record,
    main_commit: &str,
    by: &str,
    changes: &[(String, Vec<FileChange>)],
) -> Vec<u8> {
    let mut entries = Vec::new();
    let mut patch = String::new();
    for (_, files) in changes {
        for f in files {
            if let Some(text) = &f.after {
                entries.push((f.path.clone(), text.clone().into_bytes()));
            }
            patch.push_str(&unified_diff(
                &f.path,
                f.before.as_deref(),
                f.after.as_deref(),
            ));
        }
    }
    let manifest = json!({
        "repository": release.repository,
        "release": release.version,
        "release_commit": release.source_commit,
        "main_commit": main_commit,
        "by": by,
        "datasets": changes.iter().map(|(d, files)| json!({
            "dataset": d,
            "files": files,
        })).collect::<Vec<_>>(),
        "apply": "git apply changes.patch (from the repository's root), then the entity's scripts' --check",
    });
    entries.push(("changes.patch".into(), patch.into_bytes()));
    let manifest = serde_json::to_string_pretty(&manifest).unwrap_or_default() + "\n";
    entries.push(("export.json".into(), manifest.into_bytes()));
    zip(&entries)
}

/// The record of what left: each file's path and sha256.
fn recorded(changes: &[(String, Vec<FileChange>)]) -> Value {
    json!(changes
        .iter()
        .flat_map(|(d, files)| files.iter().map(move |f| json!({
            "dataset": d,
            "file": f.file,
            "path": f.path,
            "sha256": f.after.as_deref().map_or_else(|| REMOVED.to_string(), sha256),
        })))
        .collect::<Vec<_>>())
}

/// Downloads the export of `?datasets=`.
async fn export(
    State(api): State<Api>,
    Extension(caller): Extension<Caller>,
    Query(q): Query<ExportQuery>,
) -> Response {
    let datasets = names(&q.datasets);
    let sources = names(&q.sources);
    if datasets.is_empty() && sources.is_empty()
        || !datasets
            .iter()
            .chain(&sources)
            .all(|d| crate::source::valid_name(d))
    {
        return refuse(StatusCode::BAD_REQUEST, "datasets");
    }
    if !datasets.iter().all(|d| manages(&caller, d))
        || !sources.iter().all(|s| manages_source(&caller, s))
    {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    let release = match api.store.last_applied().await {
        Ok(Some(r)) => r,
        Ok(None) => return refuse(StatusCode::CONFLICT, "nothing_to_export"),
        Err(e) => return unavailable(&e.to_string()),
    };
    let mut changes = Vec::new();
    for d in datasets.iter().filter(|d| release.datasets.contains(d)) {
        match changes_of(&api, &release, d).await {
            Ok(f) if f.is_empty() => {}
            Ok(f) => changes.push((d.clone(), f)),
            Err(e) => return unavailable(&e),
        }
    }
    if !sources.is_empty() {
        let all = match release_sources(&api, &release).await {
            Ok(y) => y,
            Err(e) => return unavailable(&e),
        };
        for s in &sources {
            let Some(yaml) = all.get(s) else { continue };
            match all_source_changes(&api, &release, s, yaml.as_ref()).await {
                Ok(f) if f.is_empty() => {}
                Ok(f) => changes.push((source_key(s), f)),
                Err(e) => return unavailable(&e),
            }
        }
    }
    if changes.is_empty() {
        return refuse(StatusCode::CONFLICT, "nothing_to_export");
    }
    let main_commit = match api.catalog.commit_of("main").await {
        Ok(c) => c.unwrap_or_default(),
        Err(e) => return unavailable(&e),
    };
    let id = uuid::Uuid::new_v4();
    let names: Vec<String> = changes.iter().map(|(d, _)| d.clone()).collect();
    if let Err(e) = api
        .store
        .record_export(
            id,
            &main_commit,
            &names,
            &recorded(&changes),
            &caller.account,
        )
        .await
    {
        return unavailable(&e.to_string());
    }
    for d in &names {
        let entry = match d.strip_prefix("source:") {
            Some(s) => AuditEntry {
                action: crate::source_api::MANAGE,
                resource: format!("configuration/export/source/{s}"),
                change: Change::Created,
            },
            None => AuditEntry {
                action: MANAGE,
                resource: format!("configuration/export/{d}"),
                change: Change::Created,
            },
        };
        if let Err(e) = caller.audit(entry).await {
            return unavailable(&e);
        }
    }
    tracing::info!(export = %id, datasets = names.join(","), "configuration exported");
    let body = archive(&release, &main_commit, &caller.account, &changes);
    let name = format!("configuracion-{}-cambios.zip", release.version);
    (
        [
            (header::CONTENT_TYPE, "application/zip".to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{name}\""),
            ),
            (header::CACHE_CONTROL, "no-store".to_string()),
        ],
        body,
    )
        .into_response()
}

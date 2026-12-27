//! `GET /quality/sources/{source}/layouts/export` (decision 0114,
//! amendment of 2026-12-27, ruling 8): a files source's saved layouts as
//! its configuration repository keeps them, a `.zip` with one
//! `catalog/sources/<source>/layouts/<series>.yaml` per series (the parts'
//! newest formats, written plainly), to commit beside its rules; a release
//! carrying them saves them back as the same versions. Needs
//! `quality:ManageSources` on the source; audited.

use std::collections::BTreeMap;

use axum::extract::{Path, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Extension;
use contracts::{AuditEntry, Caller, Change};

use crate::files_api::{refuse, unavailable};
use crate::files_layouts_api::Api;
use crate::source_api::MANAGE;

type Part = (String, String, Option<String>, serde_json::Value);

/// A saved layout as it is written now: read and written again, so one
/// saved under earlier names (`latin1`, `dmy`…) exports the standard ones.
fn current(layout: &serde_json::Value) -> serde_json::Value {
    serde_json::from_value::<quality_files::Layout>(layout.clone())
        .ok()
        .and_then(|l| serde_json::to_value(l).ok())
        .unwrap_or_else(|| layout.clone())
}

/// Each series' file, by path.
pub fn files(source: &str, saved: &[crate::files_layouts::Saved]) -> Vec<(String, String)> {
    let mut by_series: BTreeMap<&str, Vec<Part>> = BTreeMap::new();
    for s in saved {
        by_series.entry(&s.series).or_default().push((
            s.part.clone(),
            s.folder.clone(),
            s.pattern.clone(),
            current(&s.layout),
        ));
    }
    by_series
        .into_iter()
        .map(|(series, parts)| {
            (
                crate::files_layouts_release::path(source, series),
                crate::files_layouts_release::write(&parts),
            )
        })
        .collect()
}

/// The source's layouts as release files.
#[utoipa::path(
    get,
    path = "/quality/sources/{source}/layouts/export",
    operation_id = "quality_export_layouts",
    params(("source" = String, Path, description = "The files source")),
    responses(
        (status = 200, description = "A .zip of catalog/sources/<source>/layouts/<series>.yaml", content_type = "application/zip"),
        (status = 403, description = "May not manage the source"),
        (status = 404, description = "No such files source"),
        (status = 409, description = "`nothing_to_export`: no layout saved"),
    ),
    tag = "files",
)]
pub(crate) async fn export(
    State(api): State<Api>,
    Extension(caller): Extension<Caller>,
    Path(source): Path<String>,
) -> Response {
    if !caller.can(MANAGE, &format!("source/{source}")) {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    match crate::files_api::is_files_source(&api.pool, &source).await {
        Ok(true) => {}
        Ok(false) => return refuse(StatusCode::NOT_FOUND, "not_found"),
        Err(e) => return unavailable("source", &e),
    }
    let saved = match crate::files_layouts::saved(&api.pool, &source).await {
        Ok(s) => s,
        Err(e) => return unavailable("layouts", &e),
    };
    if saved.is_empty() {
        return refuse(StatusCode::CONFLICT, "nothing_to_export");
    }
    let entries: Vec<(String, Vec<u8>)> = files(&source, &saved)
        .into_iter()
        .map(|(p, t)| (p, t.into_bytes()))
        .collect();
    let entry = AuditEntry {
        action: MANAGE,
        resource: format!("configuration/export/source/{source}/layouts"),
        change: Change::Created,
    };
    if let Err(e) = caller.audit(entry).await {
        return unavailable("audit", &e);
    }
    tracing::info!(source, files = entries.len(), "a source's layouts exported");
    let name = format!("layouts-{source}.zip");
    (
        [
            (header::CONTENT_TYPE, "application/zip".to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{name}\""),
            ),
            (header::CACHE_CONTROL, "no-store".to_string()),
        ],
        crate::config_export::zip(&entries),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files_layouts_release::{declare, LayoutIn};

    #[test]
    fn an_export_is_a_release_file_per_series_that_reads_back() {
        let yaml = "parts:\n  hoja_a:\n    folder: entregas\n    layout:\n      format: {format: sheet, sheet: A, first_row: 1}\n      encoding: latin1\n      header: true\n      columns: [{name: x, type: {kind: text}}]\n";
        let read = declare(
            &LayoutIn {
                source: "entregas".into(),
                series: "libro".into(),
                yaml: yaml.into(),
            },
            "configuration:0.1.0",
            "2026-12-27T00:00:00Z",
        )
        .unwrap();
        let mut old = serde_json::to_value(&read[0].layout).unwrap();
        old["encoding"]["value"] = "latin1".into();
        let saved = crate::files_layouts::Saved {
            series: "libro".into(),
            part: read[0].part.clone(),
            folder: "entregas".into(),
            pattern: None,
            layout: old,
            fingerprint: String::new(),
            columns: vec!["x".into()],
            detected_from: None,
            saved_by: "a".into(),
            saved_by_email: None,
            saved_at: chrono::Utc::now(),
        };
        let out = files("entregas", &[saved]);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].0, "catalog/sources/entregas/layouts/libro.yaml");
        // Saved under the earlier name, written by the standard one.
        assert!(out[0].1.contains("encoding: ISO-8859-1"), "{}", out[0].1);
        let back = declare(
            &LayoutIn {
                source: "entregas".into(),
                series: "libro".into(),
                yaml: out[0].1.clone(),
            },
            "b",
            "c",
        )
        .unwrap();
        assert_eq!(
            crate::files::layout_fingerprint(&back[0].layout),
            crate::files::layout_fingerprint(&read[0].layout)
        );
    }
}

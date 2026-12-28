//! A layout tried on a landed file before it is saved (decision 0114,
//! amendment of 2026-12-27, ruling 8): `POST
//! /quality/sources/{source}/layouts/preview` `{folder, name, layout}`
//! answers what a cut would make of the file's first 256 KiB (a workbook:
//! the whole book): its first rows, its rejects with their reasons, the
//! header's metadata and the control totals over the sample. The same
//! check and conversion the converter runs ([`quality_files::preview`]).
//!
//! Asks `quality:ManageSources` on the source, as detecting does. Values
//! are the entity's: whoever lacks `quality:ViewPersonalData` on every
//! dataset sees them masked (letters `x`, digits `9`, the rest kept), which
//! still shows where a field starts and ends and whether its type reads.
//! Nothing of the file is logged.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use contracts::Caller;
use serde::Deserialize;
use utoipa::ToSchema;

use crate::files_api::refuse;
use crate::files_layouts_api::{read_sample, whole, Api};
use crate::source_api::MANAGE;

/// Rows (and rejects) a preview shows at most.
pub const ROWS: usize = 50;

/// A file and the layout to try on it.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PreviewIn {
    pub folder: String,
    pub name: String,
    #[schema(value_type = Object)]
    pub layout: serde_json::Value,
}

/// [`quality_files::Preview`]: `{columns, rows, rejects: [{line, column,
/// reason, text}], loaded, rejected, metadata, metadata_errors, controls,
/// partial, masked}`.
#[derive(Debug, serde::Serialize, ToSchema)]
pub struct PreviewOut {
    #[schema(value_type = Object)]
    #[serde(flatten)]
    pub preview: serde_json::Value,
    /// Values shown masked: no `quality:ViewPersonalData` on every dataset.
    pub masked: bool,
}

/// A value's shape: letters `x`, digits `9`, the rest as it is.
#[must_use]
pub fn mask(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_ascii_digit() {
                '9'
            } else if c.is_alphabetic() {
                'x'
            } else {
                c
            }
        })
        .collect()
}

/// A file's header and trailer fields and its control totals, as the
/// page shows them, masked as a preview's ([`mask`]) for whoever may not
/// see the personal data of the datasets that read it (decision 0064, the
/// ruling of 2026-12-20: without `quality:ViewPersonalData` every source
/// column is masked; a header's field is one, whatever its type).
pub fn mask_read(
    metadata: &mut std::collections::BTreeMap<String, String>,
    checks: &mut [crate::files_cut_api::FileCheck],
) {
    for v in metadata.values_mut() {
        *v = mask(v);
    }
    for c in checks {
        c.expected = c.expected.as_deref().map(mask);
        c.found = mask(&c.found);
    }
}

fn masked(mut p: quality_files::Preview) -> quality_files::Preview {
    for row in &mut p.rows {
        for v in row.iter_mut() {
            *v = mask(v);
        }
    }
    for r in &mut p.rejects {
        r.text = mask(&r.text);
    }
    for v in p.metadata.values_mut() {
        *v = mask(v);
    }
    for c in &mut p.controls {
        c.expected = c.expected.as_deref().map(mask);
        c.found = mask(&c.found);
    }
    p
}

/// What the layout makes of the file.
#[utoipa::path(
    post,
    path = "/quality/sources/{source}/layouts/preview",
    operation_id = "quality_preview_layout",
    params(("source" = String, Path, description = "The files source")),
    request_body = PreviewIn,
    responses(
        (status = 200, description = "The file under the layout", body = PreviewOut),
        (status = 403, description = "May not manage the source"),
        (status = 404, description = "No such files source or file"),
        (status = 422, description = "`layout` (or a layout's refusal code): the layout cannot be saved as sent; a layout code (`file_width_changed`, `layout_mismatch`…): the file does not match it"),
    ),
    tag = "files",
)]
pub(crate) async fn preview(
    State(api): State<Api>,
    Extension(caller): Extension<Caller>,
    Path(source): Path<String>,
    Json(body): Json<PreviewIn>,
) -> Response {
    if !caller.can(MANAGE, &format!("source/{source}")) {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    match crate::files_api::is_files_source(&api.pool, &source).await {
        Ok(true) => {}
        Ok(false) => return refuse(StatusCode::NOT_FOUND, "not_found"),
        Err(e) => return crate::files_api::unavailable("source", &e),
    }
    let Ok(layout) = serde_json::from_value::<quality_files::Layout>(body.layout) else {
        return refuse(StatusCode::UNPROCESSABLE_ENTITY, "layout");
    };
    if let Some(code) = crate::files_layouts::invalid(&layout) {
        return refuse(StatusCode::UNPROCESSABLE_ENTITY, code);
    }
    let (lake, key, name, sample) = match read_sample(&api, &source, &body.folder, &body.name).await
    {
        Ok(r) => r,
        Err(r) => return *r,
    };
    let file = quality_files::FileRef {
        name: name.clone(),
        sha256: String::new(),
        sheet: None,
    };
    let got = if quality_files::sheet::is_workbook(&sample) {
        let bytes = match whole(lake.as_ref(), &key).await {
            Ok(b) => b,
            Err(r) => return *r,
        };
        tokio::task::spawn_blocking(move || {
            quality_files::preview_workbook(&layout, &bytes, &file, ROWS)
        })
        .await
    } else {
        let partial = sample.len() >= quality_files::SAMPLE_BYTES;
        tokio::task::spawn_blocking(move || {
            quality_files::preview(&layout, &sample, &file, ROWS, partial)
        })
        .await
    };
    let p = match got {
        Ok(Ok(p)) => p,
        Ok(Err(code)) => return refuse(StatusCode::UNPROCESSABLE_ENTITY, code.code()),
        Err(e) => return crate::files_api::unavailable("preview", &e),
    };
    let hide = !crate::personal_data::on_every_dataset(&caller);
    let p = if hide { masked(p) } else { p };
    Json(PreviewOut {
        preview: serde_json::to_value(&p).unwrap_or_default(),
        masked: hide,
    })
    .into_response()
}

#[cfg(test)]
mod tests {
    use super::mask;

    #[test]
    fn a_mask_keeps_the_shape() {
        assert_eq!(mask("Ana Pérez 0012,50-"), "xxx xxxxx 9999,99-");
        assert_eq!(mask(""), "");
    }
}

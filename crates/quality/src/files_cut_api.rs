//! What a files dataset's cut read (decision 0114, points 6 and 8), for
//! whoever sees the dataset's pipeline: each file its `convert` step
//! picked, with its counts, and its rejects by column and reason, the
//! rows a delivery must correct (names and counts only, never a value).
//!
//! | Route | Does |
//! |---|---|
//! | `GET /quality/datasets/{dataset}/cuts/{cut}/files` | `[{name, correction, read, loaded, rejected, blank, reasons: [{column, reason, rows}], metadata, checks}]` |
//!
//! Asks `quality:ViewPipelines` on `pipeline/<dataset>`, as the cuts' own
//! list does.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Extension, Json, Router};
use contracts::Caller;
use serde::Serialize;
use serde_json::Value;
use sqlx::PgPool;
use utoipa::{OpenApi, ToSchema};

use crate::files_api::{refuse, unavailable};

/// The routes.
pub fn routes(pool: PgPool) -> Router {
    Router::new()
        .route("/quality/datasets/{dataset}/cuts/{cut}/files", get(files))
        .with_state(pool)
}

#[derive(Debug, OpenApi)]
#[openapi(paths(files), components(schemas(CutFile, RejectReason, FileCheck)))]
pub struct CutFilesDoc;

/// A file a cut read.
#[derive(Debug, Serialize, ToSchema)]
pub struct CutFile {
    pub name: String,
    /// Its name was read before with other content.
    pub correction: bool,
    /// Converted by this cut's run; not (yet) when its run failed or
    /// stopped before it.
    pub converted: bool,
    pub read: u64,
    pub loaded: u64,
    pub rejected: u64,
    pub blank: u64,
    pub reasons: Vec<RejectReason>,
    /// Held out of the cut: its structure changed (`{code, item?,
    /// columns?}`), never loaded until accepted or discarded on the
    /// source's page.
    #[schema(value_type = Option<Object>)]
    pub held: Option<Value>,
    /// A fixed-width file's header and trailer fields, as shown.
    pub metadata: std::collections::BTreeMap<String, String>,
    /// Its control totals against the header (`{name, kind, field,
    /// expected, found, ok}`): one that disagrees is a finding, its rows
    /// loaded all the same.
    pub checks: Vec<FileCheck>,
    /// `metadata` and the controls' values masked (letters `x`, digits
    /// `9`): no `quality:ViewPersonalData` on the dataset.
    pub masked: bool,
}

/// A control total of a file.
#[derive(Debug, Clone, Serialize, serde::Deserialize, ToSchema)]
pub struct FileCheck {
    pub name: String,
    /// `count`, `sum`, `distinct`, `sequence`.
    pub kind: String,
    pub field: Option<String>,
    pub expected: Option<String>,
    pub found: String,
    pub ok: bool,
}

/// Rejected rows of a column (none: the whole row) for a reason.
#[derive(Debug, Serialize, ToSchema)]
pub struct RejectReason {
    pub column: Option<String>,
    /// `value_not_integer`, `value_not_decimal`, `value_not_date`,
    /// `value_too_long`, `row_field_count`, `row_bad_encoding`.
    pub reason: String,
    pub rows: u64,
}

/// Reads a conversion's tally.
fn of_tally(name: String, correction: bool, converted: bool, t: &Value) -> CutFile {
    let n = |k: &str| t.get(k).and_then(Value::as_u64).unwrap_or(0);
    let reasons = t
        .get("reasons")
        .and_then(Value::as_array)
        .map(|rs| {
            rs.iter()
                .filter_map(|r| {
                    Some(RejectReason {
                        column: r.get("column").and_then(Value::as_str).map(str::to_owned),
                        reason: r.get("reason")?.as_str()?.to_owned(),
                        rows: r.get("rows")?.as_u64()?,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    CutFile {
        name,
        correction,
        converted,
        read: n("read"),
        loaded: n("loaded"),
        rejected: n("rejected"),
        blank: n("blank"),
        reasons,
        held: None,
        metadata: t
            .get("metadata")
            .and_then(|m| serde_json::from_value(m.clone()).ok())
            .unwrap_or_default(),
        checks: t
            .get("checks")
            .and_then(|m| serde_json::from_value(m.clone()).ok())
            .unwrap_or_default(),
        masked: false,
    }
}

/// A pick's name, correction, whether converted, and its tally.
type PickRow = (String, bool, bool, Option<Value>, Option<Value>);

/// The files a cut read.
#[utoipa::path(
    get,
    path = "/quality/datasets/{dataset}/cuts/{cut}/files",
    operation_id = "quality_cut_files",
    params(
        ("dataset" = String, Path, description = "The dataset"),
        ("cut" = String, Path, description = "The cut's date, YYYY-MM-DD"),
    ),
    responses(
        (status = 200, description = "Its files, by name", body = Vec<CutFile>),
        (status = 403, description = "May not see the dataset's pipeline"),
        (status = 422, description = "`cut`: not a date"),
    ),
    tag = "files",
)]
async fn files(
    State(pool): State<PgPool>,
    Extension(caller): Extension<Caller>,
    Path((dataset, cut)): Path<(String, String)>,
) -> Response {
    if !caller.can(crate::dataset_api::VIEW, &format!("pipeline/{dataset}")) {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    let Ok(cut) = cut.parse::<chrono::NaiveDate>() else {
        return refuse(StatusCode::UNPROCESSABLE_ENTITY, "cut");
    };
    // The picks are the newest convert run's, done or failed: a failed
    // cut lists its own run's files.
    let rows: Result<Vec<PickRow>, sqlx::Error> = sqlx::query_as(
        "SELECT p.name, p.correction, p.key IS NOT NULL, c.tally, p.held FROM quality.file_picks p
           LEFT JOIN quality.file_conversions c ON c.key = p.key
          WHERE p.dataset = $1 AND p.cut = $2 ORDER BY p.name",
    )
    .bind(&dataset)
    .bind(cut)
    .fetch_all(&pool)
    .await;
    // A header's fields are the entity's data: whole only with the
    // dataset's personal data (as its columns, decision 0064).
    let sees = caller.can(crate::rule_test::PERSONAL, &format!("pipeline/{dataset}"));
    match rows {
        Ok(rows) => Json(
            rows.into_iter()
                .map(|(name, correction, converted, t, held)| {
                    let mut f = CutFile {
                        held,
                        ..of_tally(name, correction, converted, &t.unwrap_or_default())
                    };
                    if !sees && !(f.metadata.is_empty() && f.checks.is_empty()) {
                        crate::files_layouts_preview::mask_read(&mut f.metadata, &mut f.checks);
                        f.masked = true;
                    }
                    f
                })
                .collect::<Vec<_>>(),
        )
        .into_response(),
        Err(e) => unavailable("files", &e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_tally_reads_with_its_reasons() {
        let t = json!({ "read": 22, "loaded": 20, "rejected": 2, "blank": 0, "reasons": [
            { "column": null, "reason": "row_field_count", "rows": 1 },
            { "column": "valor", "reason": "value_not_decimal", "rows": 1 },
        ]});
        let f = of_tally("a.csv".into(), false, true, &t);
        assert_eq!((f.read, f.loaded, f.rejected), (22, 20, 2));
        assert_eq!(f.reasons.len(), 2);
        assert_eq!(f.reasons[1].column.as_deref(), Some("valor"));
        let t = json!({ "metadata": { "registros": "3" }, "checks": [
            { "name": "registros", "kind": "count", "field": "registros",
              "expected": "3", "found": "2", "ok": false } ]});
        let f = of_tally("p.txt".into(), false, true, &t);
        assert_eq!(f.metadata.get("registros").map(String::as_str), Some("3"));
        assert!(!f.checks[0].ok);
        assert!(of_tally("b".into(), true, false, &json!(null))
            .reasons
            .is_empty());
    }
}

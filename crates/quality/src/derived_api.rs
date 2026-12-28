//! A dataset's derived fields set from the explorer (decision 0114,
//! amendment of 2026-12-27, ruling 7), in the module's `user_router`: its
//! mapping's `derived:` block written again and committed to `main` as the
//! person, as a load strategy is (`load_api`). The mapping's other lines
//! stay as written; the result must read as a mapping (every expression
//! over mapped fields), else nothing is saved. Behind
//! `quality:ManageDatasets` on `dataset/<dataset>`; audited.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{post, put};
use axum::{Extension, Json, Router};
use contracts::{AuditEntry, Caller, Change};
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::{OpenApi, ToSchema};

use crate::draft_api::{DraftCatalog, FileSaved, MappingEdit, MANAGE};
use crate::mapping::{Mapping, MappingError};
use crate::rules_api;
use crate::source::valid_name;

/// `PUT /quality/datasets/{dataset}/derived`.
pub fn routes(catalog: Arc<dyn DraftCatalog>) -> Router {
    Router::new()
        .route(
            "/quality/datasets/{dataset}/derived",
            put(change).get(crate::derived_check::read),
        )
        .route(
            "/quality/datasets/{dataset}/derived/check",
            post(crate::derived_check::check),
        )
        .with_state(catalog)
}

/// The route's OpenAPI path and schemas.
#[derive(Debug, OpenApi)]
#[openapi(
    paths(change),
    components(schemas(DerivedBody, DerivedOne, DerivedOut))
)]
pub struct DerivedDoc;

/// One derived field.
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DerivedOne {
    /// The expression over the mapped fields.
    pub expr: String,
    /// `text`, `number`, `date` or `boolean`.
    #[serde(rename = "type")]
    pub kind: String,
    pub description: Option<String>,
}

/// Every derived field of the dataset (none: the block removed).
#[derive(Debug, Clone, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DerivedBody {
    pub fields: BTreeMap<String, DerivedOne>,
}

/// `main`'s commit with the new fields.
#[derive(Debug, Serialize, ToSchema)]
pub struct DerivedOut {
    pub commit: String,
}

pub const KINDS: [&str; 4] = ["text", "number", "date", "boolean"];

fn quoted(s: &str) -> String {
    serde_json::Value::String(s.to_owned()).to_string()
}

/// The `derived:` block of `body`, none when it has no field.
fn block(body: &DerivedBody) -> Result<Option<String>, &'static str> {
    if body.fields.is_empty() {
        return Ok(None);
    }
    let mut out = vec!["derived:".to_owned()];
    for (name, d) in &body.fields {
        if !KINDS.contains(&d.kind.as_str()) {
            return Err("derived_type");
        }
        let mut parts = vec![
            format!("expr: {}", quoted(&d.expr)),
            format!("type: {}", d.kind),
        ];
        if let Some(desc) = d.description.as_deref().filter(|s| !s.trim().is_empty()) {
            parts.push(format!("description: {}", quoted(desc)));
        }
        out.push(format!("  {}: {{ {} }}", quoted(name), parts.join(", ")));
    }
    Ok(Some(out.join("\n")))
}

/// `yaml` with its `derived:` block as `body` says, checked as a mapping:
/// `Err` names the refusal (`derived_type`, a derived field's code, or
/// `mapping`).
pub fn with_derived(yaml: &str, body: &DerivedBody) -> Result<String, &'static str> {
    Mapping::parse(yaml).map_err(|_| "mapping")?;
    let lines: Vec<&str> = yaml.lines().collect();
    let mut kept: Vec<String> = Vec::new();
    let mut skipping = false;
    for l in &lines {
        if l.starts_with("derived:") {
            skipping = true;
            continue;
        }
        if skipping && (l.starts_with([' ', '\t']) || l.trim().is_empty()) {
            continue;
        }
        skipping = false;
        kept.push((*l).to_owned());
    }
    while kept.last().is_some_and(|l| l.trim().is_empty()) {
        kept.pop();
    }
    if let Some(b) = block(body)? {
        kept.push(b);
    }
    let mut text = kept.join("\n");
    text.push('\n');
    match Mapping::parse(&text) {
        Ok(_) => Ok(text),
        Err(MappingError::Derived { code, .. }) => Err(code),
        Err(_) => Err("mapping"),
    }
}

fn refuse(code: StatusCode, error: &str) -> Response {
    (code, Json(json!({ "error": error }))).into_response()
}

/// Sets the dataset's derived fields, on `main`.
#[utoipa::path(put, path = "/quality/datasets/{dataset}/derived", operation_id = "quality_change_derived",
    tag = "rules", params(("dataset" = String, Path)), request_body = DerivedBody,
    responses((status = 200, body = DerivedOut), (status = 401), (status = 403),
        (status = 404, description = "No such dataset"),
        (status = 422, description = "`derived_type`: not text, number, date nor boolean; `derived_name`, `derived_syntax`, `derived_unknown_field`, `derived_function`: a field's name or expression; `mapping`: it does not read"),
        (status = 503)))]
async fn change(
    State(catalog): State<Arc<dyn DraftCatalog>>,
    Extension(caller): Extension<Caller>,
    Path(dataset): Path<String>,
    Json(body): Json<DerivedBody>,
) -> Response {
    if !valid_name(&dataset) || !caller.can(MANAGE, &format!("dataset/{dataset}")) {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    let yaml = match rules_api::on_main(catalog.as_ref(), &dataset).await {
        Ok(Some(files)) => files.mapping,
        Ok(None) => return refuse(StatusCode::NOT_FOUND, "not_found"),
        Err((code, error)) => return refuse(code, error),
    };
    let text = match with_derived(&yaml, &body) {
        Ok(text) => text,
        Err(why) => {
            // The field refused, and where, as the form's check says.
            let first = Mapping::parse(&yaml).ok().and_then(|m| {
                crate::derived_check::check_fields(&m, &body)
                    .into_iter()
                    .find(|f| f.error.is_some())
            });
            let body = match first {
                Some(f) => {
                    json!({ "error": why, "field": f.name, "at": f.at, "subject": f.subject })
                }
                None => json!({ "error": why }),
            };
            return (StatusCode::UNPROCESSABLE_ENTITY, Json(body)).into_response();
        }
    };
    let author = format!("{0} <{0}@accounts.invalid>", caller.account);
    let edit = MappingEdit {
        branch: "main",
        dataset: &dataset,
        body: &text,
        author: &author,
        starts: false,
    };
    let commit = match catalog.save_mapping(&edit, false).await {
        Ok(FileSaved::Saved(commit)) => commit,
        Ok(_) => return refuse(StatusCode::NOT_FOUND, "not_found"),
        Err(e) => {
            tracing::error!("derived: catalog: {e}");
            return refuse(
                StatusCode::SERVICE_UNAVAILABLE,
                crate::refusal::catalog_code(&e),
            );
        }
    };
    let entry = AuditEntry {
        action: MANAGE,
        resource: format!("dataset/{dataset}/derived"),
        change: Change::Changed,
    };
    if let Err(e) = caller.audit(entry).await {
        tracing::error!("derived: audit: {e}");
        return refuse(StatusCode::SERVICE_UNAVAILABLE, "audit_unavailable");
    }
    (StatusCode::OK, Json(DerivedOut { commit })).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAPPING: &str = "# kept\ndataset: c\nsource: c\nfields:\n  \
        Saldo: { column: saldo, type: number }\n  Tasa: { column: tasa, type: number }\n";

    fn body(expr: &str) -> DerivedBody {
        DerivedBody {
            fields: BTreeMap::from([(
                "Interes".to_string(),
                DerivedOne {
                    expr: expr.into(),
                    kind: "number".into(),
                    description: None,
                },
            )]),
        }
    }

    #[test]
    fn the_block_is_written_again_and_checked() {
        let t = with_derived(MAPPING, &body("Saldo * Tasa / 100")).unwrap();
        assert!(t.starts_with("# kept\n"));
        let m = Mapping::parse(&t).unwrap();
        assert_eq!(m.derived["Interes"].value.expr, "Saldo * Tasa / 100");
        let again = with_derived(&t, &body("Saldo + 1")).unwrap();
        assert_eq!(again.matches("derived:").count(), 1);
        assert!(with_derived(&again, &DerivedBody::default())
            .unwrap()
            .find("derived:")
            .is_none());
        assert_eq!(
            with_derived(MAPPING, &body("Otro + 1")),
            Err("derived_unknown_field")
        );
        assert_eq!(
            with_derived(MAPPING, &body("Saldo +")),
            Err("derived_syntax")
        );
    }
}

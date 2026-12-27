//! The form of a dataset's derived fields (decision 0114, amendment of
//! 2026-12-27, ruling 7): `GET /quality/datasets/{dataset}/derived` reads
//! them from `main`'s mapping, with the mapped fields an expression may
//! read; `POST …/derived/check` checks a form's fields as a save would,
//! one by one, saying where an expression is refused, and gives the
//! statement that previews them on the dataset's newest cut in silver (run
//! by the console, `quality:QueryData`, as the person: the engine masks
//! what the person may not see). Both behind `quality:ManageDatasets` on
//! `dataset/<dataset>`, as the save; nothing is written.
//!
//! A field added later is written from the next cut on: the cuts before
//! keep it empty in silver (bronze and silver are append-only), as the
//! form says.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use contracts::Caller;
use serde::Serialize;
use serde_json::json;
use utoipa::{OpenApi, ToSchema};

use crate::derived_api::{DerivedBody, KINDS};
use crate::derived_expr::{parse, ExprError};
use crate::draft_api::{DraftCatalog, MANAGE};
use crate::mapping::{Kind, Mapping};
use crate::rules_api;
use crate::source::valid_name;

/// The routes' OpenAPI paths and schemas.
#[derive(Debug, OpenApi)]
#[openapi(
    paths(read, check),
    components(schemas(
        DerivedRead,
        DerivedField,
        MappedField,
        DerivedChecked,
        FieldCheck,
        DerivedPreview
    ))
)]
pub struct DerivedCheckDoc;

/// Rows a preview reads.
pub const PREVIEW_ROWS: u32 = 20;

/// A derived field as the mapping writes it.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct DerivedField {
    pub name: String,
    pub expr: String,
    /// `text`, `number`, `date` or `boolean`.
    #[serde(rename = "type")]
    pub kind: String,
    pub description: Option<String>,
}

/// A mapped field an expression may read.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct MappedField {
    pub field: String,
    #[serde(rename = "type")]
    pub kind: String,
}

/// The dataset's derived fields on `main`.
#[derive(Debug, Serialize, ToSchema)]
pub struct DerivedRead {
    pub fields: Vec<DerivedField>,
    pub mapped: Vec<MappedField>,
    /// The functions an expression may call, by their SQL names.
    pub functions: Vec<String>,
}

/// One field of a form checked: `error` the refusal's code (`derived_type`,
/// `derived_name`, `derived_syntax`, `derived_unknown_field`,
/// `derived_function`), `at` the character where the expression stops
/// reading (syntax), `subject` the name refused (a field, a function).
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct FieldCheck {
    pub name: String,
    pub error: Option<String>,
    pub at: Option<usize>,
    pub subject: Option<String>,
}

/// The statement previewing the fields on the newest cut, for the console.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct DerivedPreview {
    /// The lake catalog it reads (the dataset's bucket's).
    pub catalog: String,
    pub statement: String,
}

/// A form checked; a preview once every field reads and the dataset has
/// a silver table.
#[derive(Debug, Serialize, ToSchema)]
pub struct DerivedChecked {
    pub fields: Vec<FieldCheck>,
    pub preview: Option<DerivedPreview>,
}

fn kind_word(k: Kind) -> &'static str {
    match k {
        Kind::Text => "text",
        Kind::Number => "number",
        Kind::Date => "date",
        Kind::Boolean => "boolean",
    }
}

fn silver_type(kind: &str) -> &'static str {
    match kind {
        "number" => "DOUBLE",
        "date" => "DATE",
        "boolean" => "BOOLEAN",
        _ => "VARCHAR",
    }
}

fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// Each field of `body` checked over `mapping`'s fields, in name order.
/// Pure.
#[must_use]
pub fn check_fields(mapping: &Mapping, body: &DerivedBody) -> Vec<FieldCheck> {
    body.fields
        .iter()
        .map(|(name, d)| {
            let refused = |error: &str, at: Option<usize>, subject: Option<String>| FieldCheck {
                name: name.clone(),
                error: Some(error.to_owned()),
                at,
                subject,
            };
            let plain = !name.is_empty()
                && !name.starts_with('_')
                && name.chars().all(|c| c.is_alphanumeric() || c == '_');
            if !plain || mapping.fields.keys().any(|f| f.eq_ignore_ascii_case(name)) {
                return refused("derived_name", None, None);
            }
            if !KINDS.contains(&d.kind.as_str()) {
                return refused("derived_type", None, None);
            }
            let field = |f: &str| {
                mapping
                    .fields
                    .contains_key(f)
                    .then(|| format!("s.{}", quoted(f)))
            };
            match parse(&d.expr, &field) {
                Ok(_) => FieldCheck {
                    name: name.clone(),
                    error: None,
                    at: None,
                    subject: None,
                },
                Err(e) => {
                    let code = e.code();
                    match e {
                        ExprError::Syntax(at) => refused(code, Some(at), None),
                        ExprError::UnknownField(f) | ExprError::Function(f) => {
                            refused(code, None, Some(f))
                        }
                    }
                }
            }
        })
        .collect()
}

/// The statement reading `body`'s fields on the newest cut of `mapping`'s
/// silver: the fields each reads, then each derived value as silver would
/// hold it. `None` when a field does not read or there is no silver.
/// Pure.
#[must_use]
pub fn preview(mapping: &Mapping, body: &DerivedBody) -> Option<DerivedPreview> {
    if body.fields.is_empty() {
        return None;
    }
    let (schema, table) = crate::layers::silver(mapping)?;
    let catalog = crate::layers_bucket::Catalogs::of(mapping.bucket.as_deref())?.lake;
    let field = |f: &str| {
        mapping
            .fields
            .contains_key(f)
            .then(|| format!("s.{}", quoted(f)))
    };
    let mut inputs: Vec<String> = Vec::new();
    let mut values = Vec::new();
    for (name, d) in &body.fields {
        let p = parse(&d.expr, &field).ok()?;
        if !KINDS.contains(&d.kind.as_str()) {
            return None;
        }
        for f in p.fields {
            let col = format!("s.{}", quoted(&f));
            if !inputs.contains(&col) {
                inputs.push(col);
            }
        }
        values.push(format!(
            "TRY(CAST({} AS {})) AS {}",
            p.sql,
            silver_type(&d.kind),
            quoted(name)
        ));
    }
    let from = format!("{catalog}.{}.{}", quoted(&schema), quoted(&table));
    inputs.extend(values);
    Some(DerivedPreview {
        catalog,
        statement: format!(
            "SELECT {} FROM {from} s WHERE s.cut = (SELECT max(cut) FROM {from}) LIMIT {PREVIEW_ROWS}",
            inputs.join(", ")
        ),
    })
}

fn refuse(code: StatusCode, error: &str) -> Response {
    (code, Json(json!({ "error": error }))).into_response()
}

async fn mapping_of(
    catalog: &dyn DraftCatalog,
    caller: &Caller,
    dataset: &str,
) -> Result<Mapping, (StatusCode, &'static str)> {
    if !valid_name(dataset) || !caller.can(MANAGE, &format!("dataset/{dataset}")) {
        return Err((StatusCode::FORBIDDEN, "forbidden"));
    }
    let yaml = match rules_api::on_main(catalog, dataset).await {
        Ok(Some(files)) => files.mapping,
        Ok(None) => return Err((StatusCode::NOT_FOUND, "not_found")),
        Err(e) => return Err(e),
    };
    Mapping::parse(&yaml).map_err(|_| (StatusCode::UNPROCESSABLE_ENTITY, "mapping"))
}

/// The dataset's derived fields and the fields they may read.
#[utoipa::path(get, path = "/quality/datasets/{dataset}/derived", operation_id = "quality_read_derived",
    tag = "rules", params(("dataset" = String, Path)),
    responses((status = 200, body = DerivedRead), (status = 401), (status = 403),
        (status = 404, description = "No such dataset"),
        (status = 422, description = "`mapping`: main's mapping does not read"), (status = 503)))]
pub(crate) async fn read(
    State(catalog): State<Arc<dyn DraftCatalog>>,
    Extension(caller): Extension<Caller>,
    Path(dataset): Path<String>,
) -> Response {
    let mapping = match mapping_of(catalog.as_ref(), &caller, &dataset).await {
        Ok(m) => m,
        Err((code, error)) => return refuse(code, error),
    };
    let fields = mapping
        .derived
        .iter()
        .map(|(name, d)| DerivedField {
            name: name.clone(),
            expr: d.value.expr.clone(),
            kind: kind_word(d.value.kind).into(),
            description: d.value.description.clone(),
        })
        .collect();
    let mapped = mapping
        .fields
        .iter()
        .map(|(f, m)| MappedField {
            field: f.clone(),
            kind: kind_word(m.value.kind).into(),
        })
        .collect();
    let mut functions: Vec<String> = crate::derived_expr::FUNCTIONS
        .iter()
        .map(|(f, _, _)| (*f).to_string())
        .collect();
    functions.sort();
    Json(DerivedRead {
        fields,
        mapped,
        functions,
    })
    .into_response()
}

/// Checks a form's derived fields as a save would, without saving.
#[utoipa::path(post, path = "/quality/datasets/{dataset}/derived/check", operation_id = "quality_check_derived",
    tag = "rules", params(("dataset" = String, Path)), request_body = DerivedBody,
    responses((status = 200, body = DerivedChecked), (status = 401), (status = 403),
        (status = 404, description = "No such dataset"),
        (status = 422, description = "`mapping`: main's mapping does not read"), (status = 503)))]
pub(crate) async fn check(
    State(catalog): State<Arc<dyn DraftCatalog>>,
    Extension(caller): Extension<Caller>,
    Path(dataset): Path<String>,
    Json(body): Json<DerivedBody>,
) -> Response {
    let mapping = match mapping_of(catalog.as_ref(), &caller, &dataset).await {
        Ok(m) => m,
        Err((code, error)) => return refuse(code, error),
    };
    let fields = check_fields(&mapping, &body);
    let preview = fields
        .iter()
        .all(|f| f.error.is_none())
        .then(|| preview(&mapping, &body))
        .flatten();
    Json(DerivedChecked { fields, preview }).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::derived_api::DerivedOne;
    use std::collections::BTreeMap;

    const MAPPING: &str = "dataset: c\nsource: c\nfields:\n  \
        Saldo: { column: saldo, type: number }\n  Tasa: { column: tasa, type: number }\n";

    fn body(fields: &[(&str, &str, &str)]) -> DerivedBody {
        DerivedBody {
            fields: fields
                .iter()
                .map(|(n, e, k)| {
                    (
                        (*n).to_string(),
                        DerivedOne {
                            expr: (*e).into(),
                            kind: (*k).into(),
                            description: None,
                        },
                    )
                })
                .collect::<BTreeMap<_, _>>(),
        }
    }

    #[test]
    fn each_field_says_where_it_is_refused() {
        let m = Mapping::parse(MAPPING).unwrap();
        let got = check_fields(
            &m,
            &body(&[
                ("Bien", "Saldo * Tasa", "number"),
                ("Funcion", "sha256(Saldo)", "text"),
                ("Otro", "Saldo + Nada", "number"),
                ("Roto", "Saldo +", "number"),
                ("Saldo", "Tasa", "number"),
                ("Tipo", "Tasa", "money"),
            ]),
        );
        let codes: Vec<(&str, Option<&str>, Option<&str>)> = got
            .iter()
            .map(|f| (f.name.as_str(), f.error.as_deref(), f.subject.as_deref()))
            .collect();
        assert_eq!(
            codes,
            [
                ("Bien", None, None),
                ("Funcion", Some("derived_function"), Some("sha256")),
                ("Otro", Some("derived_unknown_field"), Some("Nada")),
                ("Roto", Some("derived_syntax"), None),
                ("Saldo", Some("derived_name"), None),
                ("Tipo", Some("derived_type"), None),
            ]
        );
        assert!(got[3].at.is_some());
    }

    #[test]
    fn the_preview_reads_the_newest_cut_of_silver() {
        let m = Mapping::parse(MAPPING).unwrap();
        let p = preview(&m, &body(&[("Interes", "Saldo * Tasa / 100", "number")])).unwrap();
        assert_eq!(p.catalog, "lake_qd_lake");
        assert!(p
            .statement
            .starts_with("SELECT s.\"Saldo\", s.\"Tasa\", TRY(CAST("));
        assert!(p
            .statement
            .contains("AS DOUBLE)) AS \"Interes\" FROM lake_qd_lake.\"c_silver\".\"c\" s"));
        assert!(p.statement.ends_with(
            "WHERE s.cut = (SELECT max(cut) FROM lake_qd_lake.\"c_silver\".\"c\") LIMIT 20"
        ));
        assert!(preview(&m, &body(&[("X", "Saldo +", "number")])).is_none());
        assert!(preview(&m, &DerivedBody::default()).is_none());
        // The statement is one the console takes.
        assert!(crate::console::wrapped(&p.statement).is_ok());
    }
}

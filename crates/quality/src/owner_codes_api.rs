//! The names an owner code's field goes by, registered once on the owners'
//! directory (decision 0112, amendment of 2026-12-28): its mapping's
//! `owners.code_fields`. The map form proposes the owners' dashboard link
//! only for a column so named (`crate::map_form::owners`); none
//! registered, the form offers no link. Read by whoever may read the
//! directory's rules, set by whoever manages the directory
//! (`quality:ManageDatasets` on `dataset/<directory>`): the mapping's
//! `owners:` section written again and committed to `main` as the person,
//! the rest of the mapping as written; audited.

use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Extension, Json, Router};
use contracts::{AuditEntry, Caller, Change};
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::{OpenApi, ToSchema};

use crate::draft_api::{DraftCatalog, FileSaved, MappingEdit, MANAGE, VIEW};
use crate::mapping::{valid_code_field, Mapping, Owners, MAX_CODE_FIELDS};

/// `GET|PUT /quality/owners/code-fields`.
pub fn routes(catalog: Arc<dyn DraftCatalog>) -> Router {
    Router::new()
        .route("/quality/owners/code-fields", get(read).put(change))
        .with_state(catalog)
}

/// The routes' OpenAPI paths and schemas.
#[derive(Debug, OpenApi)]
#[openapi(
    paths(read, change),
    components(schemas(OwnerCodesOut, OwnerCodesBody))
)]
pub struct OwnerCodesDoc;

/// The directory and the names it registers.
#[derive(Debug, Serialize, ToSchema)]
pub struct OwnerCodesOut {
    /// The owners' directory's dataset; none when the installation has
    /// none (then nothing may be registered).
    pub directory: Option<String>,
    /// The names an owner code's field goes by, in the order registered.
    pub code_fields: Vec<String>,
    /// Whether the caller may change them.
    pub may_edit: bool,
}

/// The names to register (none: the map form offers no link).
#[derive(Debug, Clone, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct OwnerCodesBody {
    pub code_fields: Vec<String>,
}

fn refuse(code: StatusCode, error: &str) -> Response {
    (code, Json(json!({ "error": error }))).into_response()
}

/// The directory's dataset and mapping text on `main`.
async fn directory(
    catalog: &dyn DraftCatalog,
) -> Result<Option<(String, String)>, (StatusCode, &'static str)> {
    let all = catalog.mappings().await.map_err(|e| {
        tracing::error!("owner codes: catalog: {e}");
        (
            StatusCode::SERVICE_UNAVAILABLE,
            crate::refusal::catalog_code(&e),
        )
    })?;
    Ok(all.unwrap_or_default().into_iter().find_map(|m| {
        Mapping::parse(&m.yaml)
            .ok()
            .filter(Mapping::is_owners_directory)
            .map(|_| (m.dataset, m.yaml))
    }))
}

fn registered(yaml: &str) -> Vec<String> {
    Mapping::parse(yaml)
        .ok()
        .and_then(|m| m.owners)
        .map(|o| o.code_fields)
        .unwrap_or_default()
}

/// The directory and its registered names.
#[utoipa::path(get, path = "/quality/owners/code-fields", operation_id = "quality_read_owner_codes",
    tag = "rules",
    responses((status = 200, body = OwnerCodesOut), (status = 401), (status = 403), (status = 503)))]
async fn read(
    State(catalog): State<Arc<dyn DraftCatalog>>,
    Extension(caller): Extension<Caller>,
) -> Response {
    let found = match directory(catalog.as_ref()).await {
        Ok(found) => found,
        Err((code, error)) => return refuse(code, error),
    };
    let Some((dataset, yaml)) = found else {
        if !caller.can_some(VIEW) {
            return refuse(StatusCode::FORBIDDEN, "forbidden");
        }
        let out = OwnerCodesOut {
            directory: None,
            code_fields: Vec::new(),
            may_edit: false,
        };
        return (StatusCode::OK, Json(out)).into_response();
    };
    let resource = format!("dataset/{dataset}");
    if !caller.can(VIEW, &resource) {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    let out = OwnerCodesOut {
        may_edit: caller.can(MANAGE, &resource),
        code_fields: registered(&yaml),
        directory: Some(dataset),
    };
    (StatusCode::OK, Json(out)).into_response()
}

fn quoted(s: &str) -> String {
    serde_json::Value::String(s.to_owned()).to_string()
}

fn list(names: &[String]) -> String {
    let items: Vec<String> = names.iter().map(|n| quoted(n)).collect();
    format!("[{}]", items.join(", "))
}

/// The `owners:` section rendered whole (when it was not a block to edit
/// in place): its labels as written, then `names`.
fn rendered(owners: &Owners, names: &[String]) -> Vec<String> {
    let mut out = vec!["owners:".to_owned()];
    let labels = [("es", &owners.labels.es), ("en", &owners.labels.en)];
    if labels.iter().any(|(_, w)| w.iter().next().is_some()) {
        out.push("  labels:".to_owned());
        for (locale, words) in labels {
            let set: Vec<String> = words
                .iter()
                .map(|(w, v)| format!("{w}: {}", quoted(v)))
                .collect();
            if !set.is_empty() {
                out.push(format!("    {locale}: {{ {} }}", set.join(", ")));
            }
        }
    }
    if !names.is_empty() {
        out.push(format!("  code_fields: {}", list(names)));
    }
    out
}

/// `yaml` (the directory's mapping) with `owners.code_fields` as `names`
/// say, checked: `Err` names the refusal (`code_fields`: not names,
/// repeated or too many; `not_directory`; `mapping`).
pub fn with_code_fields(yaml: &str, names: &[String]) -> Result<String, &'static str> {
    let mut seen = std::collections::BTreeSet::new();
    if names.len() > MAX_CODE_FIELDS
        || names
            .iter()
            .any(|n| !valid_code_field(n) || !seen.insert(n.to_ascii_lowercase()))
    {
        return Err("code_fields");
    }
    let mapping = Mapping::parse(yaml).map_err(|_| "mapping")?;
    if !mapping.is_owners_directory() {
        return Err("not_directory");
    }
    let lines: Vec<&str> = yaml.lines().collect();
    let start = lines.iter().position(|l| {
        l.strip_prefix("owners:")
            .is_some_and(|rest| rest.is_empty() || rest.starts_with([' ', '\t', '#']))
    });
    let child = |l: &str| l.starts_with([' ', '\t']) || l.trim().is_empty();
    let mut out: Vec<String> = Vec::new();
    match start {
        // A block (`owners:` alone on its line): its `code_fields` line (and
        // a block list under it) replaced, everything else kept.
        Some(at)
            if {
                let rest = lines[at]["owners:".len()..].trim_start();
                rest.is_empty() || rest.starts_with('#')
            } =>
        {
            let end = (at + 1..lines.len())
                .find(|&i| !child(lines[i]))
                .unwrap_or(lines.len());
            let indent = lines[at + 1..end]
                .iter()
                .find(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#'))
                .map_or("  ".to_owned(), |l| {
                    l[..l.len() - l.trim_start().len()].to_owned()
                });
            out.extend(lines[..=at].iter().map(|l| (*l).to_owned()));
            let mut skipping = false;
            for l in &lines[at + 1..end] {
                let own = l
                    .strip_prefix(indent.as_str())
                    .is_some_and(|r| !r.starts_with([' ', '\t']));
                if own && l[indent.len()..].starts_with("code_fields:") {
                    skipping = true;
                    continue;
                }
                if skipping && !own {
                    continue;
                }
                skipping = false;
                out.push((*l).to_owned());
            }
            // Blank lines closing the section stay after the names.
            let mut blanks = 0;
            while out.last().is_some_and(|l| l.trim().is_empty()) {
                out.pop();
                blanks += 1;
            }
            if !names.is_empty() {
                out.push(format!("{indent}code_fields: {}", list(names)));
            }
            out.extend(std::iter::repeat_n(String::new(), blanks));
            out.extend(lines[end..].iter().map(|l| (*l).to_owned()));
        }
        // Inline (`owners: { … }`): the section written again as a block.
        Some(at) => {
            let end = (at + 1..lines.len())
                .find(|&i| !child(lines[i]))
                .unwrap_or(lines.len());
            out.extend(lines[..at].iter().map(|l| (*l).to_owned()));
            out.extend(rendered(
                mapping.owners.as_ref().unwrap_or(&Owners::default()),
                names,
            ));
            out.extend(lines[end..].iter().map(|l| (*l).to_owned()));
        }
        // None (an old directory, by its owner's e-mail): one added.
        None => {
            out.extend(lines.iter().map(|l| (*l).to_owned()));
            while out.last().is_some_and(|l| l.trim().is_empty()) {
                out.pop();
            }
            if !names.is_empty() {
                out.extend(rendered(&Owners::default(), names));
            }
        }
    }
    let mut text = out.join("\n");
    text.push('\n');
    let again = Mapping::parse(&text).map_err(|_| "mapping")?;
    let got = again.owners.map(|o| o.code_fields).unwrap_or_default();
    if got != names {
        return Err("mapping");
    }
    Ok(text)
}

/// Registers the names an owner code's field goes by, on `main`.
#[utoipa::path(put, path = "/quality/owners/code-fields", operation_id = "quality_change_owner_codes",
    tag = "rules", request_body = OwnerCodesBody,
    responses((status = 200, body = OwnerCodesOut), (status = 401), (status = 403),
        (status = 404, description = "`no_owners_directory`: the installation has no owners' directory"),
        (status = 422, description = "`code_fields`: a name not of letters, digits and `_`, repeated, or more than 20; `mapping`: the result does not read"),
        (status = 503)))]
async fn change(
    State(catalog): State<Arc<dyn DraftCatalog>>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<OwnerCodesBody>,
) -> Response {
    let found = match directory(catalog.as_ref()).await {
        Ok(found) => found,
        Err((code, error)) => return refuse(code, error),
    };
    let Some((dataset, yaml)) = found else {
        return refuse(StatusCode::NOT_FOUND, "no_owners_directory");
    };
    let resource = format!("dataset/{dataset}");
    if !caller.can(MANAGE, &resource) {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    let names: Vec<String> = body
        .code_fields
        .iter()
        .map(|n| n.trim().to_owned())
        .filter(|n| !n.is_empty())
        .collect();
    let text = match with_code_fields(&yaml, &names) {
        Ok(text) => text,
        Err(why) => return refuse(StatusCode::UNPROCESSABLE_ENTITY, why),
    };
    if text != yaml {
        let author = format!("{0} <{0}@accounts.invalid>", caller.account);
        let edit = MappingEdit {
            branch: "main",
            dataset: &dataset,
            body: &text,
            author: &author,
            starts: false,
        };
        match catalog.save_mapping(&edit, false).await {
            Ok(FileSaved::Saved(_)) => {}
            Ok(_) => return refuse(StatusCode::NOT_FOUND, "no_owners_directory"),
            Err(e) => {
                tracing::error!("owner codes: catalog: {e}");
                return refuse(
                    StatusCode::SERVICE_UNAVAILABLE,
                    crate::refusal::catalog_code(&e),
                );
            }
        }
        let entry = AuditEntry {
            action: MANAGE,
            resource: format!("{resource}/owners"),
            change: Change::Changed,
        };
        if let Err(e) = caller.audit(entry).await {
            tracing::error!("owner codes: audit: {e}");
            return refuse(StatusCode::SERVICE_UNAVAILABLE, "audit_unavailable");
        }
    }
    let out = OwnerCodesOut {
        directory: Some(dataset),
        code_fields: names,
        may_edit: true,
    };
    (StatusCode::OK, Json(out)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLOCK: &str = "# kept\ndataset: a\nsource: a\nkey: [Cod]\nowners:\n  labels:\n    \
        es: { owner: asesor }\nfields:\n  Cod: { column: cod, type: text }\n";

    fn names(n: &[&str]) -> Vec<String> {
        n.iter().map(|s| (*s).to_string()).collect()
    }

    fn got(t: &str) -> Vec<String> {
        Mapping::parse(t).unwrap().owners.unwrap().code_fields
    }

    #[test]
    fn a_block_keeps_its_lines_and_takes_the_names() {
        let t = with_code_fields(BLOCK, &names(&["CodAsesor", "CodigoAsesor"])).unwrap();
        assert!(t.starts_with("# kept\n"));
        assert!(t.contains("    es: { owner: asesor }\n"));
        assert_eq!(got(&t), ["CodAsesor", "CodigoAsesor"]);
        let again = with_code_fields(&t, &names(&["Otro"])).unwrap();
        assert_eq!(again.matches("code_fields").count(), 1);
        assert_eq!(got(&again), ["Otro"]);
        let none = with_code_fields(&again, &[]).unwrap();
        assert!(!none.contains("code_fields"));
        assert_eq!(none, BLOCK);
    }

    #[test]
    fn a_block_list_under_the_names_goes_with_them() {
        let yaml = BLOCK.replace(
            "fields:",
            "  code_fields:\n    - Viejo\n    - Otro\nfields:",
        );
        assert_eq!(got(&yaml), ["Viejo", "Otro"]);
        let t = with_code_fields(&yaml, &names(&["Nuevo"])).unwrap();
        assert_eq!(got(&t), ["Nuevo"]);
        assert!(!t.contains("Viejo"));
    }

    #[test]
    fn inline_and_old_directories_get_a_block() {
        let inline = BLOCK.replace(
            "owners:\n  labels:\n    es: { owner: asesor }\n",
            "owners: { labels: { es: { owner: asesor } } }\n",
        );
        let t = with_code_fields(&inline, &names(&["CodAsesor"])).unwrap();
        assert_eq!(got(&t), ["CodAsesor"]);
        let m = Mapping::parse(&t).unwrap();
        assert_eq!(m.owner_labels().es.owner.as_deref(), Some("asesor"));
        let old =
            "dataset: a\nsource: a\nkey: [Cod]\nfields:\n  Cod: { column: cod, type: text }\n  \
            Correo: { column: correo, type: text, roles: [owner_email] }\n";
        let t = with_code_fields(old, &names(&["CodAsesor"])).unwrap();
        assert_eq!(got(&t), ["CodAsesor"]);
        assert_eq!(with_code_fields(old, &[]).unwrap(), old);
    }

    #[test]
    fn bad_names_and_other_tables_are_refused() {
        assert_eq!(with_code_fields(BLOCK, &names(&["1x"])), Err("code_fields"));
        assert_eq!(
            with_code_fields(BLOCK, &names(&["a b"])),
            Err("code_fields")
        );
        assert_eq!(
            with_code_fields(BLOCK, &names(&["Cod", "cod"])),
            Err("code_fields")
        );
        let other = "dataset: a\nsource: a\nfields:\n  Cod: { column: cod, type: text }\n";
        assert_eq!(
            with_code_fields(other, &names(&["X"])),
            Err("not_directory")
        );
    }
}

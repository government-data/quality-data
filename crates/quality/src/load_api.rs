//! A dataset's load strategy changed from the explorer (decision 0109), in
//! the module's `user_router`: its mapping's `from.load` rewritten and
//! committed to `main` as the person, as _Map the whole table_ commits
//! fields (decision 0043). The `from:` block is written again from what
//! the mapping reads (its other lines stay as they were written); the
//! result must read as a mapping, else nothing is saved. Behind
//! `quality:ManageDatasets` on `dataset/<dataset>`; audited.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::put;
use axum::{Extension, Json, Router};
use contracts::{AuditEntry, Caller, Change};
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::{OpenApi, ToSchema};

use crate::draft_api::{DraftCatalog, FileSaved, MappingEdit, MANAGE};
use crate::mapping::{Kind, Mapping, ReadFrom, Window, MAX_OVERLAP_DAYS, MAX_WINDOW_DAYS};
use crate::rules_api;
use crate::source::valid_name;

/// `PUT /quality/datasets/{dataset}/load`.
pub fn routes(catalog: Arc<dyn DraftCatalog>, pool: Option<sqlx::PgPool>) -> Router {
    Router::new()
        .route("/quality/datasets/{dataset}/load", put(change))
        .with_state((catalog, pool))
}

/// The route's OpenAPI path and schemas.
#[derive(Debug, OpenApi)]
#[openapi(paths(change), components(schemas(LoadBody, LoadWindow, LoadOut)))]
pub struct LoadDoc;

/// How each cut loads the dataset: `snapshot`, `replace`, `incremental`,
/// `upsert` or `cdc`, with the options each takes (decision 0109).
#[derive(Debug, Clone, Default, Deserialize, ToSchema)]
pub struct LoadBody {
    pub strategy: String,
    /// `incremental`: the window's field (its own by default); `upsert`:
    /// the mapped date field the source moves on each change.
    pub field: Option<String>,
    /// `upsert`: the source column the source moves forward on each change
    /// (`rowversion`, an increasing integer), instead of `field`.
    pub version: Option<String>,
    /// `incremental`, `upsert` by date: the days read again, 0 to 31.
    pub overlap_days: Option<u32>,
    /// `incremental`: `reversal` or `fingerprint`.
    pub corrections: Option<String>,
    /// All read again each `weekly` or `monthly` period.
    pub reload: Option<String>,
    /// The date window each cut reads and evaluates (`from.window`,
    /// decision 0100), which an `incremental` load needs: set when given,
    /// else the mapping's own is kept.
    pub window: Option<LoadWindow>,
}

/// A date window: a mapped date field and the days before each cut.
#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct LoadWindow {
    /// A mapped field of type date (a source date or timestamp).
    pub field: String,
    /// 1 to 3660.
    pub days: u32,
}

/// `main`'s commit with the new load.
#[derive(Debug, Serialize, ToSchema)]
pub struct LoadOut {
    pub commit: String,
}

const STRATEGIES: [&str; 5] = ["snapshot", "replace", "incremental", "upsert", "cdc"];

/// A YAML scalar: plain when it can only be read as that text, else
/// quoted as JSON (which YAML reads).
fn scalar(s: &str) -> String {
    let plain = !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "_.$#-".contains(c))
        && s.chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && !["true", "false", "null", "yes", "no", "on", "off", "y", "n"]
            .contains(&s.to_ascii_lowercase().as_str());
    if plain {
        s.to_owned()
    } else {
        serde_json::Value::String(s.to_owned()).to_string()
    }
}

/// A name given, trimmed, if not blank.
fn named(n: Option<&str>) -> Option<&str> {
    n.map(str::trim).filter(|s| !s.is_empty())
}

/// The `load:` flow mapping of `body`, or `None` for a bare snapshot.
fn load_line(body: &LoadBody) -> Result<Option<String>, &'static str> {
    if !STRATEGIES.contains(&body.strategy.as_str()) {
        return Err("strategy");
    }
    let mut parts = vec![format!("strategy: {}", body.strategy)];
    if let Some(f) = named(body.field.as_deref()) {
        parts.push(format!("field: {}", scalar(f)));
    }
    if let Some(v) = named(body.version.as_deref()) {
        parts.push(format!("version: {}", scalar(v)));
    }
    if let Some(d) = body.overlap_days.filter(|d| *d > 0) {
        if d > MAX_OVERLAP_DAYS {
            return Err("load");
        }
        parts.push(format!("overlap_days: {d}"));
    }
    match body.corrections.as_deref() {
        None | Some("" | "reversal") => {}
        Some("fingerprint") => parts.push("corrections: fingerprint".into()),
        Some(_) => return Err("load"),
    }
    match body.reload.as_deref() {
        None | Some("") => {}
        Some(every @ ("weekly" | "monthly")) => parts.push(format!("reload: {{ every: {every} }}")),
        Some(_) => return Err("load"),
    }
    if parts.len() == 1 && body.strategy == "snapshot" {
        return Ok(None);
    }
    Ok(Some(format!("{{ {} }}", parts.join(", "))))
}

/// The window `body` asks for, checked against `mapping`: a mapped date
/// field over 1 to 3660 days; `None` keeps the mapping's own.
fn new_window(mapping: &Mapping, body: &LoadBody) -> Result<Option<Window>, &'static str> {
    let Some(w) = &body.window else {
        return Ok(None);
    };
    let field = w.field.trim();
    let date = mapping
        .fields
        .get(field)
        .is_some_and(|f| f.value.kind == Kind::Date);
    if !date {
        return Err("window_field");
    }
    if !(1..=MAX_WINDOW_DAYS).contains(&w.days) {
        return Err("window_days");
    }
    Ok(Some(Window {
        field: field.to_owned(),
        days: w.days,
    }))
}

/// The `from:` block of `from` with `load` in place of its own, and
/// `window` in place of its own when given.
fn from_block(from: &ReadFrom, window: Option<&Window>, load: Option<&str>) -> String {
    let mut out = vec![
        "from:".to_owned(),
        format!("  source: {}", scalar(&from.source)),
        format!("  table: {}", scalar(&from.table)),
    ];
    if let Some(w) = window.or(from.window.as_ref()) {
        out.push(format!(
            "  window: {{ field: {}, days: {} }}",
            scalar(&w.field),
            w.days
        ));
    }
    if let Some(l) = load {
        out.push(format!("  load: {l}"));
    }
    out.join("\n")
}

/// `yaml` with its `from.load` as `body` says, checked as a mapping:
/// `Err` names the refusal (`strategy`, `load`, `needs_window`,
/// `window_field`, `window_days`, `no_source`, `mapping`).
pub fn with_load(yaml: &str, body: &LoadBody) -> Result<String, &'static str> {
    with_load_of(yaml, body, false)
}

/// [`with_load`] for a files source when `files` (decision 0114, ruling 11
/// of 2026-12-21): an `incremental` load reads every new file whole, so it
/// needs no window (one given still filters what each cut evaluates).
pub fn with_load_of(yaml: &str, body: &LoadBody, files: bool) -> Result<String, &'static str> {
    let mapping = Mapping::parse(yaml).map_err(|_| "mapping")?;
    let from = mapping.from.as_ref().ok_or("no_source")?;
    let window = new_window(&mapping, body)?;
    let windowed = window.is_some() || from.value.window.is_some();
    if body.strategy == "incremental" && !windowed && !files {
        return Err("needs_window");
    }
    let block = from_block(&from.value, window.as_ref(), load_line(body)?.as_deref());
    // The top-level `from:` and the lines indented under it.
    let lines: Vec<&str> = yaml.lines().collect();
    let start = lines
        .iter()
        .position(|l| l.starts_with("from:"))
        .ok_or("mapping")?;
    let mut end = start + 1;
    while end < lines.len() && lines[end].starts_with([' ', '\t']) {
        end += 1;
    }
    let mut text: Vec<String> = lines[..start].iter().map(|l| (*l).to_owned()).collect();
    text.push(block);
    text.extend(lines[end..].iter().map(|l| (*l).to_owned()));
    let mut text = text.join("\n");
    if yaml.ends_with('\n') {
        text.push('\n');
    }
    Mapping::parse(&text).map_err(|_| "load")?;
    Ok(text)
}

fn refuse(code: StatusCode, error: &str) -> Response {
    (code, Json(json!({ "error": error }))).into_response()
}

/// Changes how each cut loads the dataset, on `main`.
#[utoipa::path(put, path = "/quality/datasets/{dataset}/load", operation_id = "quality_change_load",
    tag = "rules", params(("dataset" = String, Path)), request_body = LoadBody,
    responses((status = 200, body = LoadOut), (status = 401), (status = 403),
        (status = 404, description = "No such dataset"),
        (status = 422, description = "`strategy`: not one of the five; `load`: options the strategy does not take, or the mapping's checks refuse (a key, a date field); `needs_window`: `incremental` with no window given nor in the mapping; `window_field`: the window's field is not a mapped date; `window_days`: not 1 to 3660; `no_source`: the mapping reads no table; `mapping`: it does not read"),
        (status = 503)))]
async fn change(
    State((catalog, pool)): State<(Arc<dyn DraftCatalog>, Option<sqlx::PgPool>)>,
    Extension(caller): Extension<Caller>,
    Path(dataset): Path<String>,
    Json(body): Json<LoadBody>,
) -> Response {
    if !valid_name(&dataset) || !caller.can(MANAGE, &format!("dataset/{dataset}")) {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    let yaml = match rules_api::on_main(catalog.as_ref(), &dataset).await {
        Ok(Some(files)) => files.mapping,
        Ok(None) => return refuse(StatusCode::NOT_FOUND, "not_found"),
        Err((code, error)) => return refuse(code, error),
    };
    let files = match (&pool, Mapping::parse(&yaml).ok().and_then(|m| m.from)) {
        (Some(pool), Some(from)) => crate::files_api::is_files_source(pool, &from.value.source)
            .await
            .unwrap_or(false),
        _ => false,
    };
    let text = match with_load_of(&yaml, &body, files) {
        Ok(text) => text,
        Err(why) => return refuse(StatusCode::UNPROCESSABLE_ENTITY, why),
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
            tracing::error!("load: catalog: {e}");
            return refuse(
                StatusCode::SERVICE_UNAVAILABLE,
                crate::refusal::catalog_code(&e),
            );
        }
    };
    let entry = AuditEntry {
        action: MANAGE,
        resource: format!("dataset/{dataset}"),
        change: Change::Changed,
    };
    if let Err(e) = caller.audit(entry).await {
        tracing::error!("load: audit: {e}");
        return refuse(StatusCode::SERVICE_UNAVAILABLE, "audit_unavailable");
    }
    (StatusCode::OK, Json(LoadOut { commit })).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAPPING: &str = "# A comment kept.\ndataset: tx\nsource: tx\nkey: [Id]\n\
        from:\n  source: sqlserver\n  table: DMTransaccional.dbo.Tx\n  \
        window: { field: Day, days: 365 }\n  load: { strategy: snapshot }\n\
        fields:\n  Id: { column: id, type: number }\n  Day: { column: fecha, type: date }\n";

    fn body(strategy: &str) -> LoadBody {
        LoadBody {
            strategy: strategy.into(),
            ..LoadBody::default()
        }
    }

    #[test]
    fn the_from_block_takes_the_new_load_and_the_rest_stays() {
        let inc = LoadBody {
            overlap_days: Some(3),
            corrections: Some("fingerprint".into()),
            reload: Some("monthly".into()),
            ..body("incremental")
        };
        let text = with_load(MAPPING, &inc).unwrap();
        assert!(
            text.starts_with("# A comment kept.\ndataset: tx\n"),
            "{text}"
        );
        assert!(
            text.contains(
                "from:\n  source: sqlserver\n  table: DMTransaccional.dbo.Tx\n  \
             window: { field: Day, days: 365 }\n  load: { strategy: incremental, overlap_days: 3, \
             corrections: fingerprint, reload: { every: monthly } }\nfields:\n"
            ),
            "{text}"
        );
        let m = Mapping::parse(&text).unwrap();
        assert_eq!(m.incremental().map(|i| i.overlap_days), Some(3));
        // A bare snapshot drops `load:`.
        let snap = with_load(&text, &body("snapshot")).unwrap();
        assert!(!snap.contains("load:"), "{snap}");
        let v = LoadBody {
            version: Some("RV".into()),
            ..body("upsert")
        };
        let up = with_load(MAPPING, &v).unwrap();
        assert!(
            up.contains("load: { strategy: upsert, version: RV }"),
            "{up}"
        );
        assert!(with_load(MAPPING, &body("cdc")).is_ok());
    }

    #[test]
    fn an_incremental_load_takes_its_window() {
        let unwindowed = MAPPING.replace("  window: { field: Day, days: 365 }\n", "");
        let inc = LoadBody {
            window: Some(LoadWindow {
                field: "Day".into(),
                days: 30,
            }),
            corrections: Some("fingerprint".into()),
            ..body("incremental")
        };
        let text = with_load(&unwindowed, &inc).unwrap();
        assert!(
            text.contains(
                "  table: DMTransaccional.dbo.Tx\n  window: { field: Day, days: 30 }\n  \
                 load: { strategy: incremental, corrections: fingerprint }\n"
            ),
            "{text}"
        );
        let m = Mapping::parse(&text).unwrap();
        let i = m.incremental().unwrap();
        assert_eq!((i.field, i.column, i.days), ("Day", "fecha", 30));
        // A window given replaces the mapping's; none keeps it.
        let again = with_load(
            &text,
            &LoadBody {
                window: Some(LoadWindow {
                    field: "Day".into(),
                    days: 90,
                }),
                ..body("incremental")
            },
        )
        .unwrap();
        assert!(
            again.contains("window: { field: Day, days: 90 }"),
            "{again}"
        );
        let kept = with_load(&again, &body("snapshot")).unwrap();
        assert!(kept.contains("window: { field: Day, days: 90 }"), "{kept}");
    }

    #[test]
    fn what_the_mapping_refuses_is_not_saved() {
        assert_eq!(with_load(MAPPING, &body("nightly")), Err("strategy"));
        // An upsert needs a date field or a version.
        assert_eq!(with_load(MAPPING, &body("upsert")), Err("load"));
        let fp = LoadBody {
            corrections: Some("fingerprint".into()),
            ..body("cdc")
        };
        assert_eq!(with_load(MAPPING, &fp), Err("load"));
        let keyless = MAPPING.replace("key: [Id]\n", "");
        assert_eq!(with_load(&keyless, &body("cdc")), Err("load"));
        let no_from = "dataset: tx\nsource: tx\nfields:\n  Id: { column: id, type: number }\n";
        assert_eq!(with_load(no_from, &body("replace")), Err("no_source"));
        // Incremental needs a window: given, or the mapping's own.
        let unwindowed = MAPPING.replace("  window: { field: Day, days: 365 }\n", "");
        assert_eq!(
            with_load(&unwindowed, &body("incremental")),
            Err("needs_window")
        );
        // A files source's reads every new file whole: no window needed.
        let files = with_load_of(&unwindowed, &body("incremental"), true).unwrap();
        assert!(files.contains("strategy: incremental"), "{files}");
        assert!(Mapping::parse(&files).unwrap().incremental().is_none());
        let w = |field: &str, days| LoadBody {
            window: Some(LoadWindow {
                field: field.into(),
                days,
            }),
            ..body("incremental")
        };
        assert_eq!(with_load(&unwindowed, &w("Id", 30)), Err("window_field"));
        assert_eq!(with_load(&unwindowed, &w("Nope", 30)), Err("window_field"));
        assert_eq!(with_load(&unwindowed, &w("Day", 0)), Err("window_days"));
        assert_eq!(with_load(&unwindowed, &w("Day", 3661)), Err("window_days"));
        assert_eq!(scalar("true"), "\"true\"");
        assert_eq!(scalar("a b"), "\"a b\"");
    }
}

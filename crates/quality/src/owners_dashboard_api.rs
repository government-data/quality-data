//! A table's link to the owners' dashboard from its properties (decision
//! 0112, ruling 10), in the module's `user_router`. `GET` says the link
//! the table's global rules (or an old mapping) declare, the
//! installation's directory, the table's text fields one may link, and how
//! many records of the newest evaluated cut have an owner the directory
//! knows. `PUT` writes the link (or takes it out) on the global rules as a
//! draft, as any edit of that file (`quality:EditRules` on
//! `catalog/<dataset>`, audited); whoever may approve it approves the
//! draft as any other. The reference to the directory is added when the
//! file has none.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Extension, Json, Router};
use contracts::Caller;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use utoipa::{OpenApi, ToSchema};
use uuid::Uuid;

use crate::draft_api::DraftCatalog;
use crate::mapping::{Kind, Mapping};
use crate::owners_dashboard::{self as link, Asked};
use crate::refusal::refuse;
use crate::rules_api;
use crate::source::valid_name;
use quality_rules::model::GLOBAL_FILE;

const VIEW_RULES: &str = "quality:ViewRules";
const VIEW_PIPELINES: &str = "quality:ViewPipelines";

#[derive(Clone)]
struct OwnersDashboardApi {
    catalog: Arc<dyn DraftCatalog>,
    pool: Option<PgPool>,
}

/// `GET` and `PUT /quality/datasets/{dataset}/owners-dashboard`.
pub fn routes(catalog: Arc<dyn DraftCatalog>, pool: Option<PgPool>) -> Router {
    Router::new()
        .route(
            "/quality/datasets/{dataset}/owners-dashboard",
            get(read).put(change),
        )
        .with_state(OwnersDashboardApi { catalog, pool })
}

/// The routes' OpenAPI paths and schemas.
#[derive(Debug, OpenApi)]
#[openapi(
    paths(read, change),
    components(schemas(
        OwnersDashboardOut,
        OwnersLinkOut,
        OwnersDirectoryOut,
        OwnersMatchOut,
        OwnersJoinOut,
        OwnersDashboardBody
    ))
)]
pub struct OwnersDashboardDoc;

/// The table's link, the directory and what may be linked.
#[derive(Debug, Serialize, ToSchema)]
pub struct OwnersDashboardOut {
    /// Whether the table's properties offer the link at all: it is linked,
    /// or its global rules read the directory by its key with no `where`
    /// (`references`). Not on the directory itself, nor on a table whose
    /// rules do not read the directory.
    pub available: bool,
    /// The global rules' references reading the directory whole by its key:
    /// the ones a link may name.
    pub references: Vec<String>,
    /// The field the table's rules already join to the directory (a
    /// `domain` rule against one of `references`), proposed with that rule;
    /// none when no rule says it.
    pub joined: Option<OwnersJoinOut>,
    /// Per reference of `references`, the field the rules join to it alone
    /// (as `joined`, one reference at a time): what choosing it proposes.
    pub joins: Vec<OwnersJoinOut>,
    /// The link on `main`; none when the table is not linked.
    pub link: Option<OwnersLinkOut>,
    /// The installation's owners' directory; none when no mapping declares
    /// one (nothing can be linked).
    pub directory: Option<OwnersDirectoryOut>,
    /// The table is the directory itself (it is not linked to itself).
    pub is_directory: bool,
    /// The table's text fields that may hold the owner code: those named
    /// (or whose source column is named) as the directory registers an
    /// owner code's field (`code_fields`); none when it registers none.
    pub fields: Vec<String>,
    /// The names the directory registers for an owner code's field (its
    /// mapping's `owners.code_fields`); none without a directory.
    pub code_fields: Vec<String>,
    /// The newest evaluated cut's records whose owner the directory knows;
    /// none before an evaluated cut of the linked field.
    pub matched: Option<OwnersMatchOut>,
    /// What does not hold against the directory (`owner_without_directory`,
    /// `owners_dashboard_not_directory`, `owners_dashboard_key`,
    /// `owners_dashboard_self`, `owner_role_and_dashboard`): approving a
    /// draft with them is refused.
    pub problems: Vec<String>,
}

/// The link as declared.
#[derive(Debug, Serialize, ToSchema)]
pub struct OwnersLinkOut {
    /// The global rules' reference to the directory; none for the old role.
    pub reference: Option<String>,
    pub directory: Option<String>,
    pub key: Option<String>,
    pub field: String,
    /// Said by the mapping's old `owner` role (read for one version).
    pub legacy: bool,
}

/// The owners' directory: its dataset and key.
#[derive(Debug, Serialize, ToSchema)]
pub struct OwnersDirectoryOut {
    pub dataset: String,
    pub key: String,
}

/// The field the rules join to the directory, and the rule that says it.
#[derive(Debug, Serialize, ToSchema)]
pub struct OwnersJoinOut {
    pub field: String,
    pub reference: String,
    pub rule: String,
}

/// The share of a cut's records with a known owner.
#[derive(Debug, Serialize, ToSchema)]
pub struct OwnersMatchOut {
    /// `YYYY-MM-DD`.
    pub cut: String,
    /// 0 to 100.
    pub percent: f64,
}

/// The link asked: the directory (the installation's) and the table's text
/// field holding the owner code. `null` takes the link out.
#[derive(Debug, Deserialize, ToSchema)]
pub struct OwnersDashboardBody {
    pub directory: String,
    pub field: String,
    /// Which of the global rules' references to the directory the link
    /// names, when they have several; none: the first (or a new one).
    #[serde(default)]
    pub reference: Option<String>,
}

/// A refusal: its status and code.
type Refusal = (StatusCode, &'static str);

/// A cut's date and the share, as the index gives them.
type Share = (Option<String>, Option<f64>);

/// The directory among the catalog's mappings (its dataset and key), with
/// every mapping read, and the names it registers for an owner code's
/// field (`owners.code_fields`; none without a directory).
async fn directory(
    catalog: &dyn DraftCatalog,
) -> Result<(Option<(String, String)>, Vec<String>), Refusal> {
    let all = catalog.mappings().await.map_err(|e| {
        tracing::error!("owners dashboard: catalog: {e}");
        (
            StatusCode::SERVICE_UNAVAILABLE,
            crate::refusal::catalog_code(&e),
        )
    })?;
    let parsed: Vec<(String, Mapping)> = all
        .unwrap_or_default()
        .into_iter()
        .filter_map(|m| Mapping::parse(&m.yaml).ok().map(|p| (m.dataset, p)))
        .collect();
    let dir = link::directory(parsed.iter().map(|(d, m)| (d.as_str(), m)));
    let names = dir
        .as_ref()
        .and_then(|(d, _)| parsed.iter().find(|(p, _)| p == d))
        .and_then(|(_, m)| m.owners.as_ref())
        .map(|o| o.code_fields.clone())
        .unwrap_or_default();
    Ok((dir, names))
}

/// The dataset's mapping, global rules and every rules file on `main`.
async fn on_main(
    catalog: &dyn DraftCatalog,
    dataset: &str,
) -> Result<(Mapping, Option<String>, Vec<String>), Refusal> {
    let files = rules_api::on_main(catalog, dataset)
        .await?
        .ok_or((StatusCode::NOT_FOUND, "not_found"))?;
    let mapping = Mapping::parse(&files.mapping)
        .map_err(|_| (StatusCode::UNPROCESSABLE_ENTITY, "mapping"))?;
    let globals = rules_api::global_rules(&files.rules).map(str::to_string);
    let all = files.rules.into_iter().map(|(_, yaml)| yaml).collect();
    Ok((mapping, globals, all))
}

/// The share of the newest evaluated cut's records whose `field` group is
/// a code of the directory, from the index's groups.
async fn matched(pool: &PgPool, dataset: &str, field: &str) -> Option<OwnersMatchOut> {
    let row: Result<Option<Share>, sqlx::Error> = sqlx::query_as(
        "SELECT max(g.cut)::text,
                100.0 * (sum(g.records) FILTER (WHERE o.code IS NOT NULL))::double precision
                      / NULLIF(sum(g.records), 0)::double precision
           FROM quality.group_metrics g
           LEFT JOIN quality.owners o ON o.code = g.grp
          WHERE g.dataset = $1 AND g.dimension = $2
            AND g.cut = (SELECT max(cut) FROM quality.group_metrics
                          WHERE dataset = $1 AND dimension = $2)",
    )
    .bind(dataset)
    .bind(field)
    .fetch_optional(pool)
    .await;
    match row {
        Ok(Some((Some(cut), percent))) => Some(OwnersMatchOut {
            cut,
            percent: percent.unwrap_or(0.0),
        }),
        Ok(_) => None,
        Err(e) => {
            tracing::warn!(dataset, "owners dashboard: the cut's groups: {e}");
            None
        }
    }
}

/// Whether the table's field `field` is registered as an owner code's
/// field: its name or its source column among `names`.
fn registered(mapping: &Mapping, names: &[String], field: &str) -> bool {
    let column = mapping.fields.get(field).map(|f| f.value.column.as_str());
    crate::mapping::code_field_registered(names, field, column)
}

/// The table's text fields.
fn text_fields(mapping: &Mapping) -> Vec<String> {
    mapping
        .fields
        .iter()
        .filter(|(_, f)| f.value.kind == Kind::Text)
        .map(|(name, _)| name.clone())
        .collect()
}

/// A table's link to the owners' dashboard.
#[utoipa::path(get, path = "/quality/datasets/{dataset}/owners-dashboard",
    operation_id = "quality_read_owners_dashboard", tag = "rules",
    params(("dataset" = String, Path)),
    responses((status = 200, body = OwnersDashboardOut), (status = 401), (status = 403),
        (status = 404), (status = 422, description = "`mapping`: it does not read"),
        (status = 503)))]
async fn read(
    State(api): State<OwnersDashboardApi>,
    Extension(caller): Extension<Caller>,
    Path(dataset): Path<String>,
) -> Response {
    if !valid_name(&dataset)
        || !(caller.can(VIEW_RULES, &format!("catalog/{dataset}"))
            || caller.can(VIEW_PIPELINES, &format!("pipeline/{dataset}")))
    {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    let (mapping, globals, files) = match on_main(api.catalog.as_ref(), &dataset).await {
        Ok(read) => read,
        Err((code, why)) => return refuse(code, why),
    };
    let (dir, code_fields) = match directory(api.catalog.as_ref()).await {
        Ok(dir) => dir,
        Err((code, why)) => return refuse(code, why),
    };
    let found = link::link(&mapping, globals.as_deref());
    let problems = link::problems(
        &dataset,
        &mapping,
        globals.as_deref(),
        dir.as_ref().map(|(d, k)| (d.as_str(), k.as_str())),
    );
    let matched = match (&api.pool, &found) {
        (Some(pool), Some(l)) if dir.is_some() => matched(pool, &dataset, &l.field).await,
        _ => None,
    };
    let is_directory = dir.as_ref().is_some_and(|(d, _)| *d == dataset);
    let references = match &dir {
        Some((d, k)) if !is_directory => link::references_to(globals.as_deref(), (d, k)),
        _ => Vec::new(),
    };
    // Only the fields the directory registers may be linked (as the PUT
    // checks); the linked one is shown as `link` whatever it is.
    let texts: Vec<String> = text_fields(&mapping)
        .into_iter()
        .filter(|f| registered(&mapping, &code_fields, f))
        .collect();
    let join_of = |refs: &[String]| {
        dir.as_ref().and_then(|(_, key)| {
            link::joined(files.iter().map(String::as_str), refs, key)
                .filter(|j| texts.contains(&j.field))
        })
    };
    let joined = join_of(&references);
    let joins = references
        .iter()
        .filter_map(|r| join_of(std::slice::from_ref(r)))
        .map(|j| OwnersJoinOut {
            field: j.field,
            reference: j.reference,
            rule: j.rule,
        })
        .collect();
    let out = OwnersDashboardOut {
        available: found.is_some() || !references.is_empty(),
        joins,
        references,
        joined: joined.map(|j| OwnersJoinOut {
            field: j.field,
            reference: j.reference,
            rule: j.rule,
        }),
        is_directory,
        link: found.map(|l| OwnersLinkOut {
            reference: l.reference,
            directory: l.directory,
            key: l.key,
            field: l.field,
            legacy: l.legacy,
        }),
        directory: dir.map(|(dataset, key)| OwnersDirectoryOut { dataset, key }),
        fields: texts,
        code_fields,
        matched,
        problems: problems.into_iter().map(str::to_string).collect(),
    };
    Json(out).into_response()
}

/// 422 `owners_field_not_registered`, naming the field and the names the
/// directory registers.
fn not_registered(field: &str, registered: &[String]) -> Response {
    (
        StatusCode::UNPROCESSABLE_ENTITY,
        Json(serde_json::json!({
            "error": link::NOT_REGISTERED,
            "field": field,
            "registered": registered,
        })),
    )
        .into_response()
}

/// Links the table to the owners' dashboard, or takes the link out
/// (`null`), on a new draft of its global rules.
#[utoipa::path(put, path = "/quality/datasets/{dataset}/owners-dashboard",
    operation_id = "quality_change_owners_dashboard", tag = "rules",
    params(("dataset" = String, Path)),
    request_body(content = Option<OwnersDashboardBody>,
        description = "The link, or `null` to take it out"),
    responses((status = 201, body = crate::edit_api::SavedOut,
            description = "The draft of the global rules, to approve"),
        (status = 401), (status = 403), (status = 404),
        (status = 422, description = "`no_directory`: no directory declared; `directory`: not the installation's; `self`: the directory itself; `field`: not a text field of the table; `owners_field_not_registered`: the field (nor its source column) is not one of the directory's `owners.code_fields` (none registered: none may), with `field` and `registered`; `reference`: not one of the global rules' references to the directory; `owner_role`: the mapping still marks the old `owner` role; `globals`: the global rules do not read; `references`: written on one line; `lint`: with `findings`"),
        (status = 503)))]
async fn change(
    State(api): State<OwnersDashboardApi>,
    Extension(caller): Extension<Caller>,
    Path(dataset): Path<String>,
    Json(body): Json<Option<OwnersDashboardBody>>,
) -> Response {
    if !valid_name(&dataset) || !caller.can(crate::edit_api::EDIT, &format!("catalog/{dataset}")) {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    let (mapping, globals, _) = match on_main(api.catalog.as_ref(), &dataset).await {
        Ok(read) => read,
        Err((code, why)) => return refuse(code, why),
    };
    let asked = match &body {
        None => None,
        Some(b) => {
            let (dir, code_fields) = match directory(api.catalog.as_ref()).await {
                Ok((Some(dir), names)) => (dir, names),
                Ok((None, _)) => return refuse(StatusCode::UNPROCESSABLE_ENTITY, "no_directory"),
                Err((code, why)) => return refuse(code, why),
            };
            if b.directory != dir.0 {
                return refuse(StatusCode::UNPROCESSABLE_ENTITY, "directory");
            }
            if dir.0 == dataset {
                return refuse(StatusCode::UNPROCESSABLE_ENTITY, "self");
            }
            if !text_fields(&mapping).contains(&b.field) {
                return refuse(StatusCode::UNPROCESSABLE_ENTITY, "field");
            }
            if !registered(&mapping, &code_fields, &b.field) {
                return not_registered(&b.field, &code_fields);
            }
            if mapping.owner_role().is_some() {
                return refuse(StatusCode::UNPROCESSABLE_ENTITY, "owner_role");
            }
            if let Some(name) = &b.reference {
                if !link::references_to(globals.as_deref(), (&dir.0, &dir.1)).contains(name) {
                    return refuse(StatusCode::UNPROCESSABLE_ENTITY, "reference");
                }
            }
            Some((dir.1, b.field.clone()))
        }
    };
    let asked = asked.as_ref().map(|(key, field)| Asked {
        directory: body.as_ref().map_or("", |b| b.directory.as_str()),
        key,
        field,
        reference: body.as_ref().and_then(|b| b.reference.as_deref()),
    });
    let yaml = match link::with_link(&dataset, globals.as_deref(), asked) {
        Ok(yaml) => yaml,
        Err(why) => return refuse(StatusCode::UNPROCESSABLE_ENTITY, why),
    };
    let id = Uuid::new_v4().to_string();
    crate::edit_api::save_on(
        api.catalog.as_ref(),
        &caller,
        (&dataset, &id, GLOBAL_FILE),
        &yaml,
        true,
    )
    .await
}

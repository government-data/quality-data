//! The map form's routes (decision 0111), in the module's `user_router`:
//!
//! - `POST /quality/maps/{job}/proposal`: what the form proposes for a
//!   sampled table, with the key and negatives chosen so far;
//! - `POST /quality/maps/{job}/publish`: the new dataset written from the
//!   person's choices, its first cut opened;
//! - `GET`/`POST /quality/datasets/{d}/map-form`: a mapped dataset read as
//!   the form shows it, and one change set saved on it;
//! - `PUT /quality/datasets/{d}/dashboard`: the dashboard switch alone;
//! - `POST /quality/datasets/{d}/key-check`, `POST /quality/maps/{job}/key-check`
//!   and `GET /quality/key-checks/{job}`: how unique a chosen key is.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Extension, Json, Router};
use contracts::Caller;
use serde::Deserialize;
use sqlx::PgPool;
use utoipa::{OpenApi, ToSchema};
use uuid::Uuid;

use super::choices::{options, Choices, ColumnChoice};
use super::dto::{
    CellOut, ColumnOut, PairOut, ProposalOut, ProposedOwnersOut, RoleOut, TimelinessOut,
    ValidationOut,
};
use super::editor::changes::ChangeIn;
use super::editor::read::{FieldOut, MapFormOut, MayOut, RuleOut, SuggestionsOut, UnmappedOut};
use super::editor::save::{SaveBody, SaveOut};
use super::key_check::{KeyCheckAsked, KeyCheckBody, KeyCheckOut, KeyCounts};
use super::publish::{Ports, PublishOut};
use super::{editor, owners, publish, sample, Refused};
use crate::draft_api::{DraftCatalog, MANAGE, VIEW};
use crate::governed::GovernedHere;
use crate::job_map::Drafts;
use crate::proposal::{self, Patterns};

#[derive(Clone)]
struct Api {
    pool: PgPool,
    catalog: Arc<dyn DraftCatalog>,
    drafts: Option<Arc<dyn Drafts>>,
    patterns: Patterns,
}

/// The routes, over the catalog's drafts and (to publish) `main`.
pub fn routes(
    pool: PgPool,
    catalog: Arc<dyn DraftCatalog>,
    drafts: Option<Arc<dyn Drafts>>,
    patterns: Patterns,
) -> Router {
    Router::new()
        .route("/quality/maps/{job}/proposal", post(proposal_of))
        .route("/quality/maps/{job}/publish", post(publish_map))
        .route("/quality/datasets/{dataset}/map-form", get(read).post(save))
        .route("/quality/datasets/{dataset}/dashboard", put(dashboard))
        .route(
            "/quality/datasets/{dataset}/key-check",
            post(check_dataset_key),
        )
        .route("/quality/maps/{job}/key-check", post(check_map_key))
        .route("/quality/key-checks/{job}", get(read_key_check))
        .with_state(Api {
            pool,
            catalog,
            drafts,
            patterns,
        })
}

/// The routes' OpenAPI paths and schemas.
#[derive(Debug, OpenApi)]
#[openapi(
    paths(proposal_of, publish_map, read, save, dashboard, check_dataset_key, check_map_key,
        read_key_check),
    components(schemas(
        ProposalBody, ProposalOut, ColumnOut, RoleOut, CellOut, ValidationOut, PairOut,
        TimelinessOut, ProposedOwnersOut, Choices, ColumnChoice, PublishOut, MapFormOut, FieldOut,
        RuleOut, SuggestionsOut, UnmappedOut, MayOut, GovernedHere, SaveBody, ChangeIn, SaveOut,
        DashboardBody, KeyCheckBody, KeyCheckAsked, KeyCheckOut, KeyCounts
    )),
    tags((name = "map-form", description = "The map form: a table's defaults, proposed and accepted")),
)]
pub struct MapFormDoc;

/// The choices so far that change what is proposed.
#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ProposalBody {
    /// The key's columns; left out: the engine's candidates (none for a
    /// files source's table).
    pub key: Option<Vec<String>>,
    /// The amount columns that allow negatives.
    #[serde(default)]
    pub negatives: Vec<String>,
}

/// The dashboard switch.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DashboardBody {
    pub shown: bool,
}

fn internal(e: sqlx::Error) -> Refused {
    tracing::error!("map form: {e}");
    Refused::new(StatusCode::INTERNAL_SERVER_ERROR, "internal")
}

fn answer<T: serde::Serialize>(status: StatusCode, r: Result<T, Refused>) -> Response {
    match r {
        Ok(out) => (status, Json(out)).into_response(),
        Err(refused) => refused.into_response(),
    }
}

/// What the form proposes for the sampled map `job`.
#[utoipa::path(post, path = "/quality/maps/{job}/proposal", operation_id = "quality_map_proposal",
    tag = "map-form", params(("job" = String, Path)), request_body = ProposalBody,
    responses((status = 200, body = ProposalOut), (status = 401), (status = 403),
        (status = 404, description = "`not_sampled`: no sample kept for that map"),
        (status = 409, description = "`published`: the map was published")))]
async fn proposal_of(
    State(api): State<Api>,
    Extension(caller): Extension<Caller>,
    Path(job): Path<Uuid>,
    Json(body): Json<ProposalBody>,
) -> Response {
    let r = async {
        let kept = sample::of(&api.pool, job)
            .await
            .map_err(internal)?
            .ok_or(Refused::new(StatusCode::NOT_FOUND, "not_sampled"))?;
        if !caller.can(MANAGE, &format!("dataset/{}", kept.dataset)) {
            return Err(Refused::new(StatusCode::FORBIDDEN, "forbidden"));
        }
        if kept.published {
            return Err(Refused::new(StatusCode::CONFLICT, "published"));
        }
        let catalog = crate::form_documents::catalog(&api.pool)
            .await
            .map_err(internal)?;
        let choices = Choices {
            key: body.key.clone().unwrap_or_default(),
            negatives: body.negatives.clone(),
            ..Choices::default()
        };
        let files = crate::files_api::is_files_source(&api.pool, &kept.profile.source)
            .await
            .unwrap_or(false);
        let mut opts = options(&choices);
        // A files table gets no key unless the person chooses one (the
        // user's ruling of 2026-12-28): on a files table a key means the
        // latest file wins, and a proposed one silently dropped rows.
        if body.key.is_none() && !files {
            opts.key = None;
        }
        let directory = owners::directory(api.catalog.as_ref()).await?;
        opts.owners = directory
            .as_ref()
            .and_then(|d| owners::matches(&kept.profile, d));
        let p = proposal::proposed(&kept.profile, &catalog, &opts);
        let control = owners::control(&p, directory.as_ref().map(|d| d.dataset.as_str()));
        let texts = Patterns::of_job(&kept.parameters).texts();
        let shown = super::dto::Shown {
            catalog: &catalog,
            language: super::language(),
            texts: &texts,
        };
        let mut out = super::dto::proposal(&p, &kept.profile.table, control, shown);
        let layers = crate::gold_install::installed_layers(&api.pool)
            .await
            .map_err(internal)?;
        out.buckets.extend(layers);
        let fixed = crate::dataset_buckets::of(&api.pool, &kept.dataset)
            .await
            .map_err(internal)?;
        let location = crate::dataset_buckets::location_of(&api.pool, &kept.profile.source)
            .await
            .map_err(internal)?;
        out.bucket_only = fixed.or(location);
        out.files = files;
        Ok(out)
    };
    answer(StatusCode::OK, r.await)
}

/// Publishes the sampled map `job` with the person's choices.
#[utoipa::path(post, path = "/quality/maps/{job}/publish", operation_id = "quality_map_publish",
    tag = "map-form", params(("job" = String, Path)), request_body = Choices,
    responses((status = 201, body = PublishOut), (status = 401), (status = 403),
        (status = 404, description = "`not_sampled`"),
        (status = 409, description = "`published`, `dataset_exists`, or a chosen key whose check has not ended (`key_check_running`) or was never asked (`key_not_checked`; `detail` names the key)"),
        (status = 422, description = "`no_column`, `unknown_name`, `no_validation`, `no_column_mapped`, `key_repeated`, `owners_link`, `no_owners_directory`, `owners_field_not_registered` (`field` and `registered`: the field and the directory's `owners.code_fields`), `write` or `lint` (`detail` names what)"),
        (status = 503)))]
async fn publish_map(
    State(api): State<Api>,
    Extension(caller): Extension<Caller>,
    Path(job): Path<Uuid>,
    Json(choices): Json<Choices>,
) -> Response {
    let Some(drafts) = api.drafts.as_deref() else {
        return crate::refusal::no_catalog();
    };
    let ports = Ports {
        pool: &api.pool,
        drafts,
        catalog: api.catalog.as_ref(),
        patterns: &api.patterns,
    };
    answer(
        StatusCode::CREATED,
        publish::publish(ports, &caller, job, &choices).await,
    )
}

/// The mapped dataset as the form shows it.
#[utoipa::path(get, path = "/quality/datasets/{dataset}/map-form", operation_id = "quality_map_form",
    tag = "map-form", params(("dataset" = String, Path)),
    responses((status = 200, body = MapFormOut), (status = 401), (status = 403), (status = 404), (status = 503)))]
async fn read(
    State(api): State<Api>,
    Extension(caller): Extension<Caller>,
    Path(dataset): Path<String>,
) -> Response {
    if !crate::source::valid_name(&dataset) || !caller.can(VIEW, &format!("catalog/{dataset}")) {
        return Refused::new(StatusCode::FORBIDDEN, "forbidden").into_response();
    }
    answer(
        StatusCode::OK,
        editor::read(
            (&api.pool, api.catalog.as_ref(), &api.patterns),
            &caller,
            &dataset,
        )
        .await,
    )
}

/// Saves one change set on the mapped dataset.
#[utoipa::path(post, path = "/quality/datasets/{dataset}/map-form", operation_id = "quality_map_form_save",
    tag = "map-form", params(("dataset" = String, Path)), request_body = SaveBody,
    responses((status = 200, body = SaveOut), (status = 401),
        (status = 403, description = "`forbidden`, or `rules_use_field` (`detail` lists the rules)"),
        (status = 404),
        (status = 409, description = "`stale`, `governed` (a role, `measures` or `key`), `type_locked` or `field_in_use` (`detail` names why)"),
        (status = 422, description = "`unknown_name`, `key_repeated`, `key_required` (an `upsert` or `cdc` load), `write` or `lint`"), (status = 503)))]
async fn save(
    State(api): State<Api>,
    Extension(caller): Extension<Caller>,
    Path(dataset): Path<String>,
    Json(body): Json<SaveBody>,
) -> Response {
    if !crate::source::valid_name(&dataset) {
        return Refused::new(StatusCode::FORBIDDEN, "forbidden").into_response();
    }
    let ports = (&api.pool, api.catalog.as_ref(), &api.patterns);
    answer(
        StatusCode::OK,
        editor::save::save(ports, &caller, &dataset, &body).await,
    )
}

/// Registers the dataset's own dashboard, or not.
#[utoipa::path(put, path = "/quality/datasets/{dataset}/dashboard", operation_id = "quality_set_dashboard",
    tag = "map-form", params(("dataset" = String, Path)), request_body = DashboardBody,
    responses((status = 200, body = SaveOut), (status = 401), (status = 403), (status = 404), (status = 503)))]
async fn dashboard(
    State(api): State<Api>,
    Extension(caller): Extension<Caller>,
    Path(dataset): Path<String>,
    Json(body): Json<DashboardBody>,
) -> Response {
    if !crate::source::valid_name(&dataset) {
        return Refused::new(StatusCode::FORBIDDEN, "forbidden").into_response();
    }
    let r = async {
        let cur = editor::current(api.catalog.as_ref(), &dataset).await?;
        let body = SaveBody {
            expected: cur.commit,
            changes: vec![ChangeIn::SetDashboard { shown: body.shown }],
        };
        let ports = (&api.pool, api.catalog.as_ref(), &api.patterns);
        editor::save::save(ports, &caller, &dataset, &body).await
    };
    answer(StatusCode::OK, r.await)
}

/// Queues a check of how unique `key` (fields) is on the mapped dataset's
/// newest cut: counts only.
#[utoipa::path(post, path = "/quality/datasets/{dataset}/key-check",
    operation_id = "quality_check_dataset_key", tag = "map-form",
    params(("dataset" = String, Path)), request_body = KeyCheckBody,
    responses((status = 202, body = KeyCheckAsked), (status = 401),
        (status = 403, description = "`forbidden`: no `quality:ManageDatasets` on the dataset"),
        (status = 404),
        (status = 409, description = "`no_cut` (no cut with silver yet) or `no_silver`"),
        (status = 422, description = "`key_empty`, `key_repeated` or `unknown_name` (`detail` names it)"),
        (status = 503)))]
async fn check_dataset_key(
    State(api): State<Api>,
    Extension(caller): Extension<Caller>,
    Path(dataset): Path<String>,
    Json(body): Json<KeyCheckBody>,
) -> Response {
    let r = super::key_check::ask_dataset(
        &api.pool,
        api.catalog.as_ref(),
        &caller,
        &dataset,
        &body.key,
    )
    .await;
    answer(StatusCode::ACCEPTED, r)
}

/// Queues a check of how unique `key` (columns) is on the sampled map
/// `job`'s source table: counts only.
#[utoipa::path(post, path = "/quality/maps/{job}/key-check",
    operation_id = "quality_check_map_key", tag = "map-form",
    params(("job" = String, Path)), request_body = KeyCheckBody,
    responses((status = 202, body = KeyCheckAsked), (status = 401),
        (status = 403, description = "`forbidden`: no `quality:ManageDatasets` on the dataset or `quality:ViewSources` on the source"),
        (status = 404, description = "`not_sampled`"),
        (status = 409, description = "`published`"),
        (status = 422, description = "`key_empty`, `key_repeated` or `unknown_name` (`detail` names it)")))]
async fn check_map_key(
    State(api): State<Api>,
    Extension(caller): Extension<Caller>,
    Path(job): Path<Uuid>,
    Json(body): Json<KeyCheckBody>,
) -> Response {
    let r = super::key_check::ask_map(&api.pool, &caller, job, &body.key).await;
    answer(StatusCode::ACCEPTED, r)
}

/// A key check's state and, when read, its counts: the asker's only.
#[utoipa::path(get, path = "/quality/key-checks/{job}", operation_id = "quality_read_key_check",
    tag = "map-form", params(("job" = String, Path)),
    responses((status = 200, body = KeyCheckOut), (status = 401),
        (status = 404, description = "No such check, or another person's")))]
async fn read_key_check(
    State(api): State<Api>,
    Extension(caller): Extension<Caller>,
    Path(job): Path<Uuid>,
) -> Response {
    answer(
        StatusCode::OK,
        super::key_check::read(&api.pool, &caller, job).await,
    )
}

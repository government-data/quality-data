//! A files source's location from the browser (decision 0114, amendment
//! of 2026-12-22):
//!
//! | Route | Does |
//! |---|---|
//! | `GET /quality/data-buckets` | the lake's data buckets a source may read (`{buckets}`) |
//! | `POST /quality/sources/{source}/files/test` | the location as the form writes it (secrets left out kept) listed once, nothing recorded: `200` what is there, `422 {error}` why not |
//! | `POST /quality/sources/{source}/files/list` | the saved source's bucket listed now: what changed recorded (new, changed, gone, back) |
//! | `GET /quality/sources/{source}/files/listing` | where its files are and its newest listing |
//!
//! Names and counts only; no key nor secret is answered or logged.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgPool;
use utoipa::{OpenApi, ToSchema};

use crate::files_api::{is_files_source, refuse, unavailable};
use crate::files_location::{
    last_listing, location_of, refresh, LastListing, Listing, LocationFailure, Locations, Opened,
    Probe,
};
use crate::source::Source;
use crate::source_api::{MANAGE, VIEW};
use contracts::Caller;

#[derive(Clone)]
struct Api {
    pool: PgPool,
    locations: Option<Arc<dyn Locations>>,
}

/// The routes; without an adapter (no core) they answer `503`.
pub fn routes(pool: PgPool, locations: Option<Arc<dyn Locations>>) -> Router {
    Router::new()
        .route("/quality/data-buckets", get(data_buckets))
        .route("/quality/sources/{source}/files/test", post(test))
        .route("/quality/sources/{source}/files/list", post(list_now))
        .route("/quality/sources/{source}/files/listing", get(listing))
        .with_state(Api { pool, locations })
}

#[derive(Debug, OpenApi)]
#[openapi(
    paths(data_buckets, test, list_now, listing),
    components(schemas(
        DataBucketsOut,
        LocationIn,
        Probe,
        Listing,
        LastListing,
        ListingOut,
        LocationFailure
    ))
)]
pub struct LocationDoc;

/// The data buckets.
#[derive(Debug, Serialize, ToSchema)]
pub struct DataBucketsOut {
    pub buckets: Vec<String>,
}

/// A location as the form writes it.
#[derive(Debug, Deserialize, ToSchema)]
pub struct LocationIn {
    #[serde(default)]
    pub fields: BTreeMap<String, String>,
    /// Left out: the saved ones.
    #[serde(default)]
    pub secrets: BTreeMap<String, String>,
}

/// Where a source's files are, and its newest listing.
#[derive(Debug, Serialize, ToSchema)]
pub struct ListingOut {
    /// `landing`, `lake` or `s3`.
    pub location: String,
    pub bucket: Option<String>,
    pub prefix: Option<String>,
    /// Whether files may be uploaded to it (the landing only).
    pub uploads: bool,
    /// Its lake bucket is not a data bucket yet: it waits for an
    /// administrator to mark it in Settings → Lake.
    pub waiting: bool,
    pub last: Option<LastListing>,
}

fn failure(f: LocationFailure) -> Response {
    let status = match f {
        LocationFailure::LocationUnavailable => StatusCode::SERVICE_UNAVAILABLE,
        _ => StatusCode::UNPROCESSABLE_ENTITY,
    };
    (status, Json(json!({ "error": f.code() }))).into_response()
}

fn no_adapter() -> Response {
    failure(LocationFailure::LocationUnavailable)
}

/// The lake's data buckets.
#[utoipa::path(
    get,
    path = "/quality/data-buckets",
    operation_id = "quality_data_buckets",
    responses(
        (status = 200, description = "The data buckets", body = DataBucketsOut),
        (status = 403, description = "May not manage sources"),
        (status = 503, description = "`location_unavailable`"),
    ),
    tag = "files",
)]
async fn data_buckets(State(api): State<Api>, Extension(caller): Extension<Caller>) -> Response {
    if !caller.can_some(MANAGE) {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    let Some(l) = &api.locations else {
        return no_adapter();
    };
    match l.data_buckets().await {
        Ok(buckets) => Json(DataBucketsOut { buckets }).into_response(),
        Err(f) => failure(f),
    }
}

/// Lists the location the form writes, once; nothing recorded.
#[utoipa::path(
    post,
    path = "/quality/sources/{source}/files/test",
    operation_id = "quality_test_files_location",
    params(("source" = String, Path, description = "The source's name (saved or not)")),
    request_body = LocationIn,
    responses(
        (status = 200, description = "Reached: what is right under the prefix", body = Probe),
        (status = 403, description = "May not manage the source"),
        (status = 422, description = "`location_denied`, `location_not_found`, `location_unreachable`, `location_tls`, `not_a_data_bucket`, `location_invalid`"),
        (status = 503, description = "`location_unavailable`"),
    ),
    tag = "files",
)]
async fn test(
    State(api): State<Api>,
    Extension(caller): Extension<Caller>,
    Path(source): Path<String>,
    Json(body): Json<LocationIn>,
) -> Response {
    if !caller.can(MANAGE, &format!("source/{source}")) {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    let Some(l) = &api.locations else {
        return no_adapter();
    };
    let written = Source {
        name: source.clone(),
        driver: crate::source::FILES.id.into(),
        fields: body.fields,
        secrets: body.secrets,
    };
    let outcome = l.test(&written).await;
    match &outcome {
        Ok(p) => tracing::info!(source, objects = p.objects, "a files location tested"),
        Err(f) => tracing::info!(
            source,
            error = f.code(),
            "a files location tested: not reached"
        ),
    }
    match outcome {
        Ok(p) => Json(p).into_response(),
        Err(f) => failure(f),
    }
}

/// Lists the saved source's bucket now, recording what changed.
#[utoipa::path(
    post,
    path = "/quality/sources/{source}/files/list",
    operation_id = "quality_list_files_location",
    params(("source" = String, Path, description = "The files source")),
    responses(
        (status = 200, description = "Listed", body = Listing),
        (status = 403, description = "May not manage the source"),
        (status = 404, description = "No such files source"),
        (status = 409, description = "`location_landing`: its files are uploaded, not listed"),
        (status = 422, description = "The bucket could not be read: its code"),
    ),
    tag = "files",
)]
async fn list_now(
    State(api): State<Api>,
    Extension(caller): Extension<Caller>,
    Path(source): Path<String>,
) -> Response {
    if !caller.can(MANAGE, &format!("source/{source}")) {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    match is_files_source(&api.pool, &source).await {
        Ok(true) => {}
        Ok(false) => return refuse(StatusCode::NOT_FOUND, "not_found"),
        Err(e) => return unavailable("source", &e),
    }
    let Some(l) = &api.locations else {
        return no_adapter();
    };
    if let Ok(quality_files::location::Location::Lake { bucket, prefix }) =
        location_of(&api.pool, &source).await
    {
        if let Err(f) = crate::files_location::claim(l.as_ref(), &source, &bucket, &prefix).await {
            return failure(f);
        }
    }
    let opened = match l.open(&source).await {
        Ok(o) => o,
        Err(f) => return failure(f),
    };
    let Opened::At { location, files } = opened else {
        return refuse(StatusCode::CONFLICT, "location_landing");
    };
    let spool = crate::files_api::spool_dir();
    let by = caller.account.clone();
    match refresh(
        &api.pool,
        &source,
        &location,
        files.as_ref(),
        &spool,
        (None, Some(&by)),
    )
    .await
    {
        Ok(listing) => {
            // Its files checked against their sets now, in the background:
            // the page shows each one's verdict as it comes.
            let (pool, src, store) = (api.pool.clone(), source.clone(), files.clone());
            tokio::spawn(async move {
                if let Err(e) =
                    crate::files_sets::check_pending(&pool, &src, store.as_ref(), None, 500).await
                {
                    tracing::warn!(source = src, "checking the listed files: {e}");
                }
            });
            // A gone file is recorded (its listing and a WARN line) and,
            // asked by a person, audited on the file: never a value.
            for name in &listing.gone_names {
                let entry = contracts::AuditEntry {
                    action: MANAGE,
                    resource: format!("source/{source}/file/files/{name}"),
                    change: contracts::Change::Deleted,
                };
                if let Err(e) = caller.audit(entry).await {
                    tracing::warn!(source, "a gone file's audit: {e}");
                }
            }
            Json(listing).into_response()
        }
        Err(e) => {
            let f = crate::files_location::classify_text(&e);
            failure(f)
        }
    }
}

/// Where the source's files are and its newest listing.
#[utoipa::path(
    get,
    path = "/quality/sources/{source}/files/listing",
    operation_id = "quality_files_listing",
    params(("source" = String, Path, description = "The files source")),
    responses(
        (status = 200, description = "Its location and newest listing", body = ListingOut),
        (status = 403, description = "May not view the source"),
        (status = 404, description = "No such files source"),
    ),
    tag = "files",
)]
async fn listing(
    State(api): State<Api>,
    Extension(caller): Extension<Caller>,
    Path(source): Path<String>,
) -> Response {
    if !caller.can(VIEW, &format!("source/{source}")) {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    match is_files_source(&api.pool, &source).await {
        Ok(true) => {}
        Ok(false) => return refuse(StatusCode::NOT_FOUND, "not_found"),
        Err(e) => return unavailable("source", &e),
    }
    let location = match location_of(&api.pool, &source).await {
        Ok(l) => l,
        Err(e) => return unavailable("source", &e),
    };
    let last = match last_listing(&api.pool, &source).await {
        Ok(l) => l,
        Err(e) => return unavailable("listing", &e),
    };
    let (bucket, prefix) = location
        .bucket_prefix()
        .map(|(b, p)| (Some(b.to_string()), Some(p.to_string())))
        .unwrap_or_default();
    Json(ListingOut {
        location: location.kind().into(),
        bucket,
        prefix,
        uploads: location.takes_uploads(),
        waiting: crate::files_location::waiting(&source),
        last,
    })
    .into_response()
}

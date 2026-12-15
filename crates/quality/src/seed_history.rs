//! A configuration repository's seed sown into a source (decision 0110):
//! the repository's command applies its steps on the source's server and
//! records each step applied or undone here, so the platform says what is
//! sown into each source. In the module's `user_router`, on the resource
//! `source/<name>`:
//!
//! - `GET /quality/sources/{name}/seed` (`quality:ViewSources`): each
//!   step's state and the events, newest first;
//! - `POST /quality/sources/{name}/seed` (`quality:ManageSources`): one
//!   step applied or undone, in order, audited on
//!   `source/<name>/seed/<step>`.
//!
//! Append-only: a step's state is its newest event. Steps are applied in
//! their order and undone from the newest down, as the command does; a
//! record out of that order is refused.

use std::collections::BTreeMap;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Extension, Json, Router};
use chrono::{DateTime, Utc};
use contracts::{AuditEntry, Caller, Change};
use serde::{Deserialize, Serialize};
use sqlx::types::Json as SqlJson;
use sqlx::PgPool;
use utoipa::{OpenApi, ToSchema};

use crate::source_api::{MANAGE, VIEW};

/// The most events listed.
const MAX_LISTED: i64 = 500;
/// The most tables a record counts.
const MAX_TABLES: usize = 100;
/// The longest release and table name, in characters.
const MAX_TEXT: usize = 200;

/// The routes.
pub fn routes(pool: PgPool) -> Router {
    Router::new()
        .route("/quality/sources/{name}/seed", get(history).post(record))
        .with_state(pool)
}

/// The routes' OpenAPI paths and schemas.
#[derive(Debug, OpenApi)]
#[openapi(
    paths(history, record),
    components(schemas(SeedHistory, SeedStep, SeedEvent, SeedRecord, SeedRefusal)),
    tags((name = "sources", description = "The sources and the driver catalog")),
)]
pub struct SeedHistoryDoc;

/// One event: a step applied or undone.
#[derive(Debug, Clone, Serialize, ToSchema, sqlx::FromRow)]
pub struct SeedEvent {
    /// The step's id, `NNNN-name`.
    pub step: String,
    /// `applied` or `undone`.
    pub event: String,
    /// `sha256:` and 64 hex digits: the step's content when it was recorded.
    pub hash: String,
    /// The repository's release (version, tag or commit).
    pub release: String,
    /// Rows written (applied) or removed (undone), by table.
    #[schema(value_type = BTreeMap<String, i64>)]
    pub rows: SqlJson<BTreeMap<String, i64>>,
    /// The account that recorded it.
    pub recorded_by: String,
    #[schema(value_type = String)]
    pub recorded_at: DateTime<Utc>,
}

/// A step as it stands: its newest event.
#[derive(Debug, Serialize, ToSchema)]
pub struct SeedStep {
    pub step: String,
    /// `applied` or `undone`.
    pub state: String,
    pub hash: String,
    pub release: String,
    #[schema(value_type = BTreeMap<String, i64>)]
    pub rows: BTreeMap<String, i64>,
    pub recorded_by: String,
    #[schema(value_type = String)]
    pub recorded_at: DateTime<Utc>,
}

/// A source's seed: its steps in their order and the events, newest first.
#[derive(Debug, Serialize, ToSchema)]
pub struct SeedHistory {
    pub source: String,
    pub steps: Vec<SeedStep>,
    pub events: Vec<SeedEvent>,
}

/// A step applied or undone, as the repository's command records it.
#[derive(Debug, Deserialize, ToSchema)]
pub struct SeedRecord {
    /// `NNNN-name`: four digits, then lower-case letters, digits and dashes.
    pub step: String,
    /// `sha256:` and 64 lower-case hex digits.
    pub hash: String,
    /// The repository's release, 1 to 200 characters.
    pub release: String,
    /// `applied` or `undone`.
    pub event: String,
    /// Rows by table, at most 100 tables, none negative.
    #[serde(default)]
    pub rows: BTreeMap<String, i64>,
}

/// Why a record is refused: `forbidden`, `not_found` (no such source),
/// `step`, `hash`, `release`, `event`, `rows`, `already_applied`,
/// `not_applied` or `out_of_order`.
#[derive(Debug, Serialize, ToSchema)]
pub struct SeedRefusal {
    pub error: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Refused(StatusCode, &'static str);

impl IntoResponse for Refused {
    fn into_response(self) -> Response {
        crate::refusal::refuse(self.0, self.1)
    }
}

fn internal(what: impl std::fmt::Display) -> Refused {
    tracing::error!("seed history: {what}");
    Refused(StatusCode::INTERNAL_SERVER_ERROR, "internal")
}

const FORBIDDEN: Refused = Refused(StatusCode::FORBIDDEN, "forbidden");

fn resource(name: &str) -> String {
    format!("source/{name}")
}

/// Whether `step` is `NNNN-name`.
fn valid_step(step: &str) -> bool {
    let b = step.as_bytes();
    b.len() >= 6
        && b.len() <= 68
        && b[..4].iter().all(u8::is_ascii_digit)
        && b[4] == b'-'
        && b[5..]
            .iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
        && b[5] != b'-'
}

fn valid_hash(hash: &str) -> bool {
    hash.strip_prefix("sha256:").is_some_and(|h| {
        h.len() == 64
            && h.bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
    })
}

fn valid_text(text: &str) -> bool {
    let n = text.chars().count();
    n > 0 && n <= MAX_TEXT && !text.chars().any(char::is_control)
}

/// The record checked on its own: its fields' shape.
fn checked(r: &SeedRecord) -> Result<(), Refused> {
    let unprocessable = |what| Err(Refused(StatusCode::UNPROCESSABLE_ENTITY, what));
    if !valid_step(&r.step) {
        return unprocessable("step");
    }
    if !valid_hash(&r.hash) {
        return unprocessable("hash");
    }
    if !valid_text(&r.release) {
        return unprocessable("release");
    }
    if r.event != "applied" && r.event != "undone" {
        return unprocessable("event");
    }
    if r.rows.len() > MAX_TABLES || r.rows.iter().any(|(t, n)| !valid_text(t) || *n < 0) {
        return unprocessable("rows");
    }
    Ok(())
}

/// Whether `event` of `step` may follow the steps' `states` (each step's
/// newest event): applied when not applied and no later step is; undone
/// when applied and no later step is.
fn in_order(states: &BTreeMap<String, String>, step: &str, event: &str) -> Result<(), Refused> {
    let conflict = |what| Err(Refused(StatusCode::CONFLICT, what));
    let applied = states.get(step).is_some_and(|s| s == "applied");
    if event == "applied" && applied {
        return conflict("already_applied");
    }
    if event == "undone" && !applied {
        return conflict("not_applied");
    }
    let later = states
        .iter()
        .any(|(s, state)| s.as_str() > step && state == "applied");
    if later {
        return conflict("out_of_order");
    }
    Ok(())
}

async fn events(pool: &PgPool, source: &str) -> Result<Vec<SeedEvent>, sqlx::Error> {
    sqlx::query_as(
        "SELECT step, event, hash, release, rows, recorded_by, recorded_at \
         FROM quality.source_seed_events WHERE source = $1 \
         ORDER BY recorded_at DESC, id DESC LIMIT $2",
    )
    .bind(source)
    .bind(MAX_LISTED)
    .fetch_all(pool)
    .await
}

/// Each step's newest event, in the steps' order.
async fn steps(
    executor: impl sqlx::PgExecutor<'_>,
    source: &str,
) -> Result<Vec<SeedStep>, sqlx::Error> {
    let rows: Vec<SeedEvent> = sqlx::query_as(
        "SELECT DISTINCT ON (step) step, event, hash, release, rows, recorded_by, recorded_at \
         FROM quality.source_seed_events WHERE source = $1 \
         ORDER BY step, recorded_at DESC, id DESC",
    )
    .bind(source)
    .fetch_all(executor)
    .await?;
    Ok(rows
        .into_iter()
        .map(|e| SeedStep {
            step: e.step,
            state: e.event,
            hash: e.hash,
            release: e.release,
            rows: e.rows.0,
            recorded_by: e.recorded_by,
            recorded_at: e.recorded_at,
        })
        .collect())
}

async fn view(pool: &PgPool, source: &str) -> Result<SeedHistory, sqlx::Error> {
    Ok(SeedHistory {
        source: source.to_string(),
        steps: steps(pool, source).await?,
        events: events(pool, source).await?,
    })
}

/// The source's seed: its steps and the events, newest first.
#[utoipa::path(get, path = "/quality/sources/{name}/seed", operation_id = "quality_source_seed",
    tag = "sources", params(("name" = String, Path, description = "The source's name")),
    responses((status = 200, body = SeedHistory), (status = 401), (status = 403),
        (status = 404, description = "No such source and no seed recorded for it",
            body = SeedRefusal)))]
async fn history(
    State(pool): State<PgPool>,
    Extension(caller): Extension<Caller>,
    Path(name): Path<String>,
) -> Result<Json<SeedHistory>, Refused> {
    if !caller.can(VIEW, &resource(&name)) {
        return Err(FORBIDDEN);
    }
    let seen = view(&pool, &name).await.map_err(internal)?;
    if seen.events.is_empty()
        && !crate::source_store::exists(&pool, &name)
            .await
            .map_err(internal)?
    {
        return Err(Refused(StatusCode::NOT_FOUND, "not_found"));
    }
    Ok(Json(seen))
}

/// Records a step applied or undone on the source's server, audited.
#[utoipa::path(post, path = "/quality/sources/{name}/seed", operation_id = "quality_record_seed",
    tag = "sources", params(("name" = String, Path, description = "The source's name")),
    request_body = SeedRecord,
    responses((status = 200, description = "Recorded; the source's seed", body = SeedHistory),
        (status = 401), (status = 403),
        (status = 404, description = "No such source", body = SeedRefusal),
        (status = 409, description = "Out of the steps' order", body = SeedRefusal),
        (status = 422, description = "A field is malformed", body = SeedRefusal)))]
async fn record(
    State(pool): State<PgPool>,
    Extension(caller): Extension<Caller>,
    Path(name): Path<String>,
    Json(body): Json<SeedRecord>,
) -> Result<Json<SeedHistory>, Refused> {
    if !caller.can(MANAGE, &resource(&name)) {
        return Err(FORBIDDEN);
    }
    checked(&body)?;
    if !crate::source_store::exists(&pool, &name)
        .await
        .map_err(internal)?
    {
        return Err(Refused(StatusCode::NOT_FOUND, "not_found"));
    }
    let mut tx = pool.begin().await.map_err(internal)?;
    // One record of a source's seed at a time: the order is checked and
    // written under the same lock.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('quality.seed:' || $1))")
        .bind(&name)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    let states: BTreeMap<String, String> = steps(&mut *tx, &name)
        .await
        .map_err(internal)?
        .into_iter()
        .map(|s| (s.step, s.state))
        .collect();
    in_order(&states, &body.step, &body.event)?;
    sqlx::query(
        "INSERT INTO quality.source_seed_events \
         (source, step, hash, release, event, rows, recorded_by) \
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(&name)
    .bind(&body.step)
    .bind(&body.hash)
    .bind(&body.release)
    .bind(&body.event)
    .bind(SqlJson(&body.rows))
    .bind(&caller.account)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    let change = if body.event == "applied" {
        Change::Created
    } else {
        Change::Deleted
    };
    caller
        .audit(AuditEntry {
            action: MANAGE,
            resource: format!("source/{name}/seed/{}", body.step),
            change,
        })
        .await
        .map_err(|e| internal(format!("audit: {e}")))?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(view(&pool, &name).await.map_err(internal)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(step: &str, hash: &str, release: &str, event: &str) -> SeedRecord {
        SeedRecord {
            step: step.into(),
            hash: hash.into(),
            release: release.into(),
            event: event.into(),
            rows: BTreeMap::new(),
        }
    }

    const HASH: &str = "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    #[test]
    fn a_record_names_a_step_its_hash_release_and_event() {
        assert!(checked(&rec("0001-base", HASH, "v0.1.0", "applied")).is_ok());
        assert!(checked(&rec("0012-day-b", HASH, "eb8cc10", "undone")).is_ok());
        let refused = |r: SeedRecord| checked(&r).unwrap_err().1;
        for step in [
            "001-base",
            "0001base",
            "0001-",
            "0001--x",
            "0001-Base",
            "0001-a b",
        ] {
            assert_eq!(refused(rec(step, HASH, "v1", "applied")), "step", "{step}");
        }
        assert_eq!(
            refused(rec("0001-base", "sha256:ab", "v1", "applied")),
            "hash"
        );
        assert_eq!(
            refused(rec("0001-base", &HASH.to_uppercase(), "v1", "applied")),
            "hash"
        );
        assert_eq!(refused(rec("0001-base", HASH, "", "applied")), "release");
        assert_eq!(
            refused(rec("0001-base", HASH, "v1\n", "applied")),
            "release"
        );
        assert_eq!(refused(rec("0001-base", HASH, "v1", "done")), "event");
        let mut negative = rec("0001-base", HASH, "v1", "applied");
        negative.rows.insert("DMTransaccional.dbo.T".into(), -1);
        assert_eq!(refused(negative), "rows");
    }

    #[test]
    fn steps_are_applied_in_order_and_undone_from_the_newest() {
        let states = |pairs: &[(&str, &str)]| -> BTreeMap<String, String> {
            pairs
                .iter()
                .map(|(s, e)| ((*s).to_string(), (*e).to_string()))
                .collect()
        };
        let none = states(&[]);
        assert!(in_order(&none, "0001-base", "applied").is_ok());
        assert_eq!(
            in_order(&none, "0001-base", "undone").unwrap_err().1,
            "not_applied"
        );
        let one = states(&[("0001-base", "applied")]);
        assert_eq!(
            in_order(&one, "0001-base", "applied").unwrap_err().1,
            "already_applied"
        );
        assert!(in_order(&one, "0002-day-b", "applied").is_ok());
        assert!(in_order(&one, "0001-base", "undone").is_ok());
        let two = states(&[("0001-base", "applied"), ("0002-day-b", "applied")]);
        assert_eq!(
            in_order(&two, "0001-base", "undone").unwrap_err().1,
            "out_of_order"
        );
        let gap = states(&[("0001-base", "undone"), ("0002-day-b", "applied")]);
        assert_eq!(
            in_order(&gap, "0001-base", "applied").unwrap_err().1,
            "out_of_order"
        );
        let back = states(&[("0001-base", "applied"), ("0002-day-b", "undone")]);
        assert!(in_order(&back, "0002-day-b", "applied").is_ok());
        assert!(in_order(&back, "0001-base", "undone").is_ok());
    }
}

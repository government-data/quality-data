//! An owner's codes delegated to another person until a day (decision
//! 0098, the ruling of 2026-12-07: an owner may hand the correction of
//! its findings to someone else for a while). While a delegation lives
//! (not revoked, its day not past in the platform's time zone) the
//! delegate reads that code's rows as its owner does
//! ([`crate::owner_grants`]) and gets a copy of the owner's campaign
//! e-mails ([`crate::campaigns::sender`]). The delegate must be an owner
//! or a group supervisor: the delegation widens the rows they read, it
//! gives no action.
//!
//! In the module's `user_router`, behind `admin:ManageUsers` (the core's)
//! or `quality:LinkOwners`, as the links ([`crate::owner_links_api`]):
//!
//! - `GET /quality/owner-people`: every person with their link, groups
//!   and live delegations, and the owners' directory (codes, groups),
//!   for the administrators' page;
//! - `GET /quality/owner-delegations`: the delegations, the past ones
//!   included (newest first, at most [`MAX_LISTED`]);
//! - `POST /quality/owner-delegations`: one made, audited;
//! - `POST /quality/owner-delegations/{id}/revoke`: one revoked, audited.
//!
//! Audited by the delegate (`person/<account>/delegation/<id>`), never a
//! code.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use chrono::{DateTime, Duration, NaiveDate, Utc};
use contracts::{AuditEntry, Caller, Change};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use utoipa::{OpenApi, ToSchema};
use uuid::Uuid;

use crate::owner_links::Linker;
use crate::owner_links_api::{LINK, MANAGE};

/// The longest a delegation lasts: a year from today.
pub const MAX_DAYS: i64 = 366;
/// The longest reason, in characters.
const MAX_REASON: usize = 500;
/// The most delegations listed.
const MAX_LISTED: i64 = 1000;

/// Today in the platform's time zone (decision 0079).
pub async fn today(pool: &PgPool, now: DateTime<Utc>) -> Result<NaiveDate, sqlx::Error> {
    let tz = crate::schedule_store::platform_timezone(pool).await?;
    let tz: chrono_tz::Tz = tz.parse().unwrap_or(chrono_tz::UTC);
    Ok(now.with_timezone(&tz).date_naive())
}

/// The live delegations: each delegate's codes.
pub async fn live(pool: &PgPool) -> Result<BTreeMap<String, Vec<String>>, sqlx::Error> {
    let day = today(pool, Utc::now()).await?;
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT delegate, owner FROM quality.owner_delegations \
         WHERE revoked_at IS NULL AND until >= $1 ORDER BY delegate, owner",
    )
    .bind(day)
    .fetch_all(pool)
    .await?;
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (delegate, code) in rows {
        out.entry(delegate).or_default().push(code);
    }
    Ok(out)
}

/// The live delegates of `code`, each with its delegation's last day.
pub async fn delegates_of(
    pool: &PgPool,
    code: &str,
) -> Result<Vec<(String, NaiveDate)>, sqlx::Error> {
    let day = today(pool, Utc::now()).await?;
    sqlx::query_as(
        "SELECT delegate, until FROM quality.owner_delegations \
         WHERE owner = $1 AND revoked_at IS NULL AND until >= $2 ORDER BY delegate",
    )
    .bind(code)
    .bind(day)
    .fetch_all(pool)
    .await
}

/// The routes.
pub fn routes(linker: Arc<Linker>) -> Router {
    Router::new()
        .route("/quality/owner-people", get(people))
        .route("/quality/owner-delegations", get(list).post(create))
        .route("/quality/owner-delegations/{id}/revoke", post(revoke))
        .with_state(linker)
}

/// The routes' OpenAPI paths and schemas.
#[derive(Debug, OpenApi)]
#[openapi(
    paths(people, list, create, revoke),
    components(schemas(OwnerPeople, OwnerPerson, OwnerEntry, Delegation,
        DelegationsOut, DelegationBody, DelegationRefusal)),
    tags((name = "owners", description = "A person's owner link and supervised groups")),
)]
pub struct OwnerDelegationsDoc;

/// A person as the administrators' page shows them.
#[derive(Debug, Serialize, ToSchema)]
pub struct OwnerPerson {
    pub account: String,
    pub email: String,
    /// The owner code; none when unlinked.
    pub owner: Option<String>,
    /// `email`, `admin` or `none`.
    pub source: String,
    pub groups: Vec<String>,
    /// The codes delegated to them now.
    pub delegated: Vec<String>,
}

/// An owner of the directory.
#[derive(Debug, Serialize, ToSchema)]
pub struct OwnerEntry {
    pub code: String,
    pub group: Option<String>,
    pub active: Option<bool>,
    /// The people linked to it.
    pub linked: Vec<String>,
}

/// Every person and the directory.
#[derive(Debug, Serialize, ToSchema)]
pub struct OwnerPeople {
    pub people: Vec<OwnerPerson>,
    pub owners: Vec<OwnerEntry>,
}

/// A delegation.
#[derive(Debug, Serialize, ToSchema, sqlx::FromRow)]
pub struct Delegation {
    #[schema(value_type = String)]
    pub id: Uuid,
    pub owner: String,
    /// The delegate's account.
    pub delegate: String,
    /// Its last day, `YYYY-MM-DD`, in the platform's time zone.
    #[schema(value_type = String)]
    pub until: NaiveDate,
    pub reason: String,
    pub created_by: String,
    #[schema(value_type = String)]
    pub created_at: DateTime<Utc>,
    pub revoked_by: Option<String>,
    #[schema(value_type = Option<String>)]
    pub revoked_at: Option<DateTime<Utc>>,
    /// `live`, `ended` (its day passed) or `revoked`.
    #[sqlx(skip)]
    pub state: String,
}

/// The delegations, newest first.
#[derive(Debug, Serialize, ToSchema)]
pub struct DelegationsOut {
    pub delegations: Vec<Delegation>,
}

/// A delegation to make.
#[derive(Debug, Deserialize, ToSchema)]
pub struct DelegationBody {
    pub owner: String,
    /// The delegate's account.
    pub delegate: String,
    /// Its last day, `YYYY-MM-DD`: today at the earliest, a year at most.
    #[schema(value_type = String)]
    pub until: NaiveDate,
    /// Why, 1 to 500 characters.
    pub reason: String,
}

/// Why it is refused: `forbidden`, `not_found`, `owner` (not in the
/// directory), `delegate` (no such person, or the owner itself), `until`,
/// `reason`, `exists` (that code is delegated to that person already) or
/// `revoked`.
#[derive(Debug, Serialize, ToSchema)]
pub struct DelegationRefusal {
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
    tracing::error!("owner delegations: {what}");
    Refused(StatusCode::INTERNAL_SERVER_ERROR, "internal")
}

const FORBIDDEN: Refused = Refused(StatusCode::FORBIDDEN, "forbidden");

fn may(caller: &Caller) -> Result<(), Refused> {
    if caller.can(MANAGE, "*") || caller.can(LINK, "*") {
        Ok(())
    } else {
        Err(FORBIDDEN)
    }
}

/// A delegation's state on `day`.
fn state(d: &Delegation, day: NaiveDate) -> &'static str {
    if d.revoked_at.is_some() {
        "revoked"
    } else if d.until < day {
        "ended"
    } else {
        "live"
    }
}

/// The body checked against `day`: the reason trimmed.
fn checked(body: &DelegationBody, day: NaiveDate) -> Result<String, Refused> {
    let unprocessable = |what| Refused(StatusCode::UNPROCESSABLE_ENTITY, what);
    if body.until < day || body.until > day + Duration::days(MAX_DAYS) {
        return Err(unprocessable("until"));
    }
    let reason = body.reason.trim();
    if reason.is_empty() || reason.chars().count() > MAX_REASON {
        return Err(unprocessable("reason"));
    }
    if body.owner.trim().is_empty() || body.delegate.trim().is_empty() {
        return Err(unprocessable("owner"));
    }
    Ok(reason.to_string())
}

async fn audited(caller: &Caller, delegate: &str, id: Uuid, change: Change) -> Result<(), Refused> {
    caller
        .audit(AuditEntry {
            action: LINK,
            resource: format!("person/{delegate}/delegation/{id}"),
            change,
        })
        .await
        .map_err(|e| internal(format!("audit: {e}")))
}

/// Every person with their link, groups and live delegations, and the
/// owners' directory.
#[utoipa::path(get, path = "/quality/owner-people", operation_id = "quality_owner_people", tag = "owners",
    responses((status = 200, body = OwnerPeople), (status = 401), (status = 403)))]
async fn people(
    State(linker): State<Arc<Linker>>,
    Extension(caller): Extension<Caller>,
) -> Result<Json<OwnerPeople>, Refused> {
    may(&caller)?;
    let pool = linker.pool();
    let links = crate::owner_links::links(pool).await.map_err(internal)?;
    let groups = crate::owner_links::supervised_groups(pool)
        .await
        .map_err(internal)?;
    let delegated = live(pool).await.map_err(internal)?;
    let mut people: Vec<OwnerPerson> = linker
        .emails_all()
        .await
        .map_err(internal)?
        .into_iter()
        .map(|(account, email)| {
            let link = links.get(&account);
            let source = match link {
                Some(l) if l.by_admin => "admin",
                Some(_) => "email",
                None => "none",
            };
            OwnerPerson {
                owner: link.and_then(|l| l.owner.clone()),
                source: source.into(),
                groups: groups.get(&account).cloned().unwrap_or_default(),
                delegated: delegated.get(&account).cloned().unwrap_or_default(),
                account,
                email,
            }
        })
        .collect();
    people.sort_by(|a, b| a.email.cmp(&b.email));
    let mut linked: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (account, l) in &links {
        if let Some(code) = &l.owner {
            linked
                .entry(code.clone())
                .or_default()
                .push(account.clone());
        }
    }
    let rows: Vec<(String, Option<String>, Option<bool>)> =
        sqlx::query_as("SELECT code, group_code, active FROM quality.owners ORDER BY code")
            .fetch_all(pool)
            .await
            .map_err(internal)?;
    let owners = rows
        .into_iter()
        .map(|(code, group, active)| OwnerEntry {
            linked: linked.get(&code).cloned().unwrap_or_default(),
            code,
            group,
            active,
        })
        .collect();
    Ok(Json(OwnerPeople { people, owners }))
}

async fn all(pool: &PgPool) -> Result<Vec<Delegation>, sqlx::Error> {
    let day = today(pool, Utc::now()).await?;
    let mut rows: Vec<Delegation> = sqlx::query_as(
        "SELECT id, owner, delegate, until, reason, created_by, created_at, revoked_by, \
         revoked_at FROM quality.owner_delegations ORDER BY created_at DESC LIMIT $1",
    )
    .bind(MAX_LISTED)
    .fetch_all(pool)
    .await?;
    for d in &mut rows {
        d.state = state(d, day).into();
    }
    Ok(rows)
}

/// The delegations, newest first.
#[utoipa::path(get, path = "/quality/owner-delegations", operation_id = "quality_owner_delegations", tag = "owners",
    responses((status = 200, body = DelegationsOut), (status = 401), (status = 403)))]
async fn list(
    State(linker): State<Arc<Linker>>,
    Extension(caller): Extension<Caller>,
) -> Result<Json<DelegationsOut>, Refused> {
    may(&caller)?;
    let delegations = all(linker.pool()).await.map_err(internal)?;
    Ok(Json(DelegationsOut { delegations }))
}

/// Delegates an owner's code to a person until a day, audited.
#[utoipa::path(post, path = "/quality/owner-delegations", operation_id = "quality_delegate_owner", tag = "owners",
    request_body = DelegationBody,
    responses((status = 200, body = DelegationsOut), (status = 401), (status = 403),
        (status = 409, body = DelegationRefusal), (status = 422, body = DelegationRefusal)))]
async fn create(
    State(linker): State<Arc<Linker>>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<DelegationBody>,
) -> Result<Json<DelegationsOut>, Refused> {
    may(&caller)?;
    let pool = linker.pool();
    let day = today(pool, Utc::now()).await.map_err(internal)?;
    let reason = checked(&body, day)?;
    let owner = body.owner.trim();
    let delegate = body.delegate.trim();
    let known: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM quality.owners WHERE code = $1)")
            .bind(owner)
            .fetch_one(pool)
            .await
            .map_err(internal)?;
    if !known {
        return Err(Refused(StatusCode::UNPROCESSABLE_ENTITY, "owner"));
    }
    let own = crate::owner_links::link(pool, delegate)
        .await
        .map_err(internal)?
        .and_then(|l| l.owner);
    let exists = linker.email_of(delegate).await.map_err(internal)?.is_some();
    if !exists || own.as_deref() == Some(owner) {
        return Err(Refused(StatusCode::UNPROCESSABLE_ENTITY, "delegate"));
    }
    let mut tx = pool.begin().await.map_err(internal)?;
    let id: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO quality.owner_delegations (owner, delegate, until, reason, created_by) \
         VALUES ($1, $2, $3, $4, $5) ON CONFLICT (owner, delegate) WHERE revoked_at IS NULL \
         DO NOTHING RETURNING id",
    )
    .bind(owner)
    .bind(delegate)
    .bind(body.until)
    .bind(&reason)
    .bind(&caller.account)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    let id = id.ok_or(Refused(StatusCode::CONFLICT, "exists"))?;
    audited(&caller, delegate, id, Change::Created).await?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(DelegationsOut {
        delegations: all(pool).await.map_err(internal)?,
    }))
}

/// Revokes a delegation, audited.
#[utoipa::path(post, path = "/quality/owner-delegations/{id}/revoke", operation_id = "quality_revoke_delegation", tag = "owners",
    params(("id" = String, Path)),
    responses((status = 200, body = DelegationsOut), (status = 401), (status = 403),
        (status = 404, body = DelegationRefusal), (status = 409, body = DelegationRefusal)))]
async fn revoke(
    State(linker): State<Arc<Linker>>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<String>,
) -> Result<Json<DelegationsOut>, Refused> {
    may(&caller)?;
    let not_found = Refused(StatusCode::NOT_FOUND, "not_found");
    let id = Uuid::parse_str(&id).map_err(|_| not_found)?;
    let pool = linker.pool();
    let mut tx = pool.begin().await.map_err(internal)?;
    let row: Option<(String, Option<DateTime<Utc>>)> = sqlx::query_as(
        "SELECT delegate, revoked_at FROM quality.owner_delegations WHERE id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    let (delegate, revoked) = row.ok_or(not_found)?;
    if revoked.is_some() {
        return Err(Refused(StatusCode::CONFLICT, "revoked"));
    }
    sqlx::query(
        "UPDATE quality.owner_delegations SET revoked_by = $2, revoked_at = now() WHERE id = $1",
    )
    .bind(id)
    .bind(&caller.account)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    audited(&caller, &delegate, id, Change::Deleted).await?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(DelegationsOut {
        delegations: all(pool).await.map_err(internal)?,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(until: &str, reason: &str) -> DelegationBody {
        DelegationBody {
            owner: "5001".into(),
            delegate: "a2".into(),
            until: until.parse().unwrap(),
            reason: reason.into(),
        }
    }

    #[test]
    fn a_delegation_lasts_from_today_to_a_year_with_a_reason() {
        let day: NaiveDate = "2026-12-07".parse().unwrap();
        assert_eq!(
            checked(&body("2026-12-07", " vacaciones "), day),
            Ok("vacaciones".into())
        );
        assert!(checked(&body("2027-12-08", "x"), day).is_ok());
        let refused = |b: &DelegationBody| checked(b, day).unwrap_err().1;
        assert_eq!(refused(&body("2026-12-06", "x")), "until");
        assert_eq!(refused(&body("2027-12-09", "x")), "until");
        assert_eq!(refused(&body("2026-12-08", "  ")), "reason");
        assert_eq!(refused(&body("2026-12-08", &"x".repeat(501))), "reason");
    }

    #[test]
    fn a_delegation_lives_until_its_day_unless_revoked() {
        let d = |until: &str, revoked: bool| Delegation {
            id: Uuid::nil(),
            owner: "5001".into(),
            delegate: "a2".into(),
            until: until.parse().unwrap(),
            reason: "x".into(),
            created_by: "a1".into(),
            created_at: Utc::now(),
            revoked_by: revoked.then(|| "a1".into()),
            revoked_at: revoked.then(Utc::now),
            state: String::new(),
        };
        let day: NaiveDate = "2026-12-07".parse().unwrap();
        assert_eq!(state(&d("2026-12-07", false), day), "live");
        assert_eq!(state(&d("2026-12-06", false), day), "ended");
        assert_eq!(state(&d("2026-12-31", true), day), "revoked");
    }
}

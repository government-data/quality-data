//! A person's owner link and supervised groups, for administrators
//! (decision 0098, rulings 1 and 4), in the module's `user_router`, behind
//! `admin:ManageUsers` (the core's) or `quality:LinkOwners` asked of the
//! request's [`Caller`]:
//!
//! - `GET /quality/people/{account}/owner`: the link, where it comes
//!   from (`email`, `admin` or `none`) and the groups it supervises;
//! - `PUT …/owner`: an administrator's override (an owner code, or
//!   none), which the e-mail match then leaves alone;
//! - `DELETE …/owner`: the override removed, linked by e-mail again;
//! - `PUT /quality/people/{account}/groups`: the groups it supervises;
//! - `GET /quality/owner-groups`: the groups the owners' directory
//!   knows, to choose from.
//!
//! Each change is audited before it holds, by the person's link or groups
//! (`person/<account>/owner`, `…/groups`), never a code or a group, as
//! `quality:LinkOwners`: the core keeps in its chain only a module's own
//! actions, so the audit of an `admin:ManageUsers` caller was refused and
//! every change answered 500.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, put};
use axum::{Extension, Json, Router};
use contracts::{AuditEntry, Caller, Change};
use serde::{Deserialize, Serialize};
use utoipa::{OpenApi, ToSchema};

use crate::owner_links::{link, Linker};

pub const MANAGE: &str = "admin:ManageUsers";
/// The module's own action for the same, and the one audited.
pub const LINK: &str = "quality:LinkOwners";
/// The longest owner code or group, in characters.
const MAX_NAME: usize = 64;
/// The most groups one supervisor holds.
const MAX_GROUPS: usize = 500;

/// The routes.
pub fn routes(linker: Arc<Linker>) -> Router {
    Router::new()
        .route(
            "/quality/people/{account}/owner",
            get(read).put(set).delete(unset),
        )
        .route("/quality/people/{account}/groups", put(set_groups))
        .route("/quality/owner-groups", get(groups))
        .with_state(linker)
}

/// The routes' OpenAPI paths and schemas.
#[derive(Debug, OpenApi)]
#[openapi(
    paths(read, set, unset, set_groups, groups),
    components(schemas(OwnerLinkOut, OwnerBody, GroupsBody, GroupsOut, LinkRefusal)),
    tags((name = "owners", description = "A person's owner link and supervised groups")),
)]
pub struct OwnerLinksDoc;

/// A person's owner link and the groups they supervise.
#[derive(Debug, Serialize, ToSchema)]
pub struct OwnerLinkOut {
    /// The owner code; none when unlinked.
    pub owner: Option<String>,
    /// `email` (matched with the owners' directory), `admin` (an
    /// administrator's override) or `none`.
    pub source: String,
    /// The groups a group supervisor reads, by name.
    pub groups: Vec<String>,
}

/// An administrator's override: an owner code, or none to link to none.
#[derive(Debug, Deserialize, ToSchema)]
pub struct OwnerBody {
    pub owner: Option<String>,
}

/// The groups a person supervises, every one.
#[derive(Debug, Deserialize, ToSchema)]
pub struct GroupsBody {
    pub groups: Vec<String>,
}

/// The groups the owners' directory knows.
#[derive(Debug, Serialize, ToSchema)]
pub struct GroupsOut {
    pub groups: Vec<String>,
}

/// Why a change is refused: `forbidden`, `not_found`, `owner` or
/// `groups`.
#[derive(Debug, Serialize, ToSchema)]
pub struct LinkRefusal {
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
    tracing::error!("owner links: {what}");
    Refused(StatusCode::INTERNAL_SERVER_ERROR, "internal")
}

const FORBIDDEN: Refused = Refused(StatusCode::FORBIDDEN, "forbidden");
const NOT_FOUND: Refused = Refused(StatusCode::NOT_FOUND, "not_found");

/// A code or group: trimmed, 1 to [`MAX_NAME`] characters.
fn name(raw: &str) -> Option<String> {
    let t = raw.trim();
    (!t.is_empty() && t.chars().count() <= MAX_NAME).then(|| t.to_string())
}

/// The groups as given: each a name, each once, at most [`MAX_GROUPS`].
pub fn checked_groups(raw: &[String]) -> Option<Vec<String>> {
    if raw.len() > MAX_GROUPS {
        return None;
    }
    let mut out: Vec<String> = raw.iter().map(|o| name(o)).collect::<Option<_>>()?;
    out.sort();
    out.dedup();
    Some(out)
}

/// The caller may manage people, and `account` is one.
async fn allowed(linker: &Linker, caller: &Caller, account: &str) -> Result<(), Refused> {
    if !caller.can(MANAGE, "*") && !caller.can(LINK, "*") {
        return Err(FORBIDDEN);
    }
    match linker.email_of(account).await {
        Ok(Some(_)) => Ok(()),
        Ok(None) => Err(NOT_FOUND),
        Err(e) => Err(internal(e)),
    }
}

async fn out(linker: &Linker, account: &str) -> Result<OwnerLinkOut, Refused> {
    let l = link(linker.pool(), account).await.map_err(internal)?;
    let groups: Vec<String> = sqlx::query_scalar(
        "SELECT group_code FROM quality.group_supervisors WHERE account = $1 ORDER BY group_code",
    )
    .bind(account)
    .fetch_all(linker.pool())
    .await
    .map_err(internal)?;
    let source = match &l {
        Some(l) if l.by_admin => "admin",
        Some(_) => "email",
        None => "none",
    };
    Ok(OwnerLinkOut {
        owner: l.and_then(|l| l.owner),
        source: source.into(),
        groups,
    })
}

async fn audited(caller: &Caller, resource: String) -> Result<(), Refused> {
    caller
        .audit(AuditEntry {
            action: LINK,
            resource,
            change: Change::Changed,
        })
        .await
        .map_err(|e| internal(format!("audit: {e}")))
}

/// A person's owner link and supervised groups.
#[utoipa::path(get, path = "/quality/people/{account}/owner", operation_id = "quality_person_owner", tag = "owners",
    params(("account" = String, Path)),
    responses((status = 200, body = OwnerLinkOut), (status = 401), (status = 403),
        (status = 404, body = LinkRefusal)))]
async fn read(
    State(linker): State<Arc<Linker>>,
    Extension(caller): Extension<Caller>,
    Path(account): Path<String>,
) -> Result<Json<OwnerLinkOut>, Refused> {
    allowed(&linker, &caller, &account).await?;
    Ok(Json(out(&linker, &account).await?))
}

/// Overrides a person's owner link, audited.
#[utoipa::path(put, path = "/quality/people/{account}/owner", operation_id = "quality_set_person_owner", tag = "owners",
    params(("account" = String, Path)),
    request_body = OwnerBody,
    responses((status = 200, body = OwnerLinkOut), (status = 401), (status = 403),
        (status = 404, body = LinkRefusal), (status = 422, body = LinkRefusal)))]
async fn set(
    State(linker): State<Arc<Linker>>,
    Extension(caller): Extension<Caller>,
    Path(account): Path<String>,
    Json(body): Json<OwnerBody>,
) -> Result<Json<OwnerLinkOut>, Refused> {
    allowed(&linker, &caller, &account).await?;
    let owner = match &body.owner {
        Some(a) => Some(name(a).ok_or(Refused(StatusCode::UNPROCESSABLE_ENTITY, "owner"))?),
        None => None,
    };
    let mut tx = linker.pool().begin().await.map_err(internal)?;
    sqlx::query(
        "INSERT INTO quality.person_owners (account, owner, source) VALUES ($1, $2, 'admin') \
         ON CONFLICT (account) DO UPDATE \
         SET owner = EXCLUDED.owner, source = 'admin', updated_at = now()",
    )
    .bind(&account)
    .bind(&owner)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    audited(&caller, format!("person/{account}/owner")).await?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(out(&linker, &account).await?))
}

/// Removes an administrator's override: the person is linked by e-mail
/// again, audited.
#[utoipa::path(delete, path = "/quality/people/{account}/owner", operation_id = "quality_unset_person_owner", tag = "owners",
    params(("account" = String, Path)),
    responses((status = 200, body = OwnerLinkOut), (status = 401), (status = 403),
        (status = 404, body = LinkRefusal)))]
async fn unset(
    State(linker): State<Arc<Linker>>,
    Extension(caller): Extension<Caller>,
    Path(account): Path<String>,
) -> Result<Json<OwnerLinkOut>, Refused> {
    allowed(&linker, &caller, &account).await?;
    let mut tx = linker.pool().begin().await.map_err(internal)?;
    sqlx::query("DELETE FROM quality.person_owners WHERE account = $1 AND source = 'admin'")
        .bind(&account)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    audited(&caller, format!("person/{account}/owner")).await?;
    tx.commit().await.map_err(internal)?;
    linker.relink(&account).await.map_err(internal)?;
    Ok(Json(out(&linker, &account).await?))
}

/// Replaces the groups a person supervises, audited.
#[utoipa::path(put, path = "/quality/people/{account}/groups", operation_id = "quality_set_person_groups", tag = "owners",
    params(("account" = String, Path)),
    request_body = GroupsBody,
    responses((status = 200, body = OwnerLinkOut), (status = 401), (status = 403),
        (status = 404, body = LinkRefusal), (status = 422, body = LinkRefusal)))]
async fn set_groups(
    State(linker): State<Arc<Linker>>,
    Extension(caller): Extension<Caller>,
    Path(account): Path<String>,
    Json(body): Json<GroupsBody>,
) -> Result<Json<OwnerLinkOut>, Refused> {
    allowed(&linker, &caller, &account).await?;
    let groups =
        checked_groups(&body.groups).ok_or(Refused(StatusCode::UNPROCESSABLE_ENTITY, "groups"))?;
    let mut tx = linker.pool().begin().await.map_err(internal)?;
    sqlx::query("DELETE FROM quality.group_supervisors WHERE account = $1")
        .bind(&account)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    for group in &groups {
        sqlx::query("INSERT INTO quality.group_supervisors (account, group_code) VALUES ($1, $2)")
            .bind(&account)
            .bind(group)
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
    }
    audited(&caller, format!("person/{account}/groups")).await?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(out(&linker, &account).await?))
}

/// The groups of the owners' directory, to assign.
#[utoipa::path(get, path = "/quality/owner-groups", operation_id = "quality_owner_groups", tag = "owners",
    responses((status = 200, body = GroupsOut), (status = 401), (status = 403)))]
async fn groups(
    State(linker): State<Arc<Linker>>,
    Extension(caller): Extension<Caller>,
) -> Result<Json<GroupsOut>, Refused> {
    if !caller.can(MANAGE, "*") && !caller.can(LINK, "*") {
        return Err(FORBIDDEN);
    }
    let groups: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT group_code FROM quality.owners WHERE group_code IS NOT NULL ORDER BY group_code",
    )
    .fetch_all(linker.pool())
    .await
    .map_err(internal)?;
    Ok(Json(GroupsOut { groups }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_are_names_each_once() {
        let given = ["  102 ".to_string(), "101".into(), "102".into()];
        assert_eq!(
            checked_groups(&given),
            Some(vec!["101".into(), "102".into()])
        );
        assert_eq!(checked_groups(&[" ".into()]), None);
        assert_eq!(checked_groups(&["x".repeat(MAX_NAME + 1)]), None);
        assert_eq!(checked_groups(&vec!["1".to_string(); MAX_GROUPS + 1]), None);
    }
}

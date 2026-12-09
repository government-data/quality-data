//! A person's advisor link and supervised offices, for administrators
//! (decision 0098, rulings 1 and 4), in the module's `user_router`, behind
//! `admin:ManageUsers` (the core's) or `quality:LinkAdvisors` asked of the
//! request's [`Caller`]:
//!
//! - `GET /quality/people/{account}/advisor`: the link, where it comes
//!   from (`email`, `admin` or `none`) and the offices it supervises;
//! - `PUT …/advisor`: an administrator's override (an advisor code, or
//!   none), which the e-mail match then leaves alone;
//! - `DELETE …/advisor`: the override removed, linked by e-mail again;
//! - `PUT /quality/people/{account}/offices`: the offices it supervises;
//! - `GET /quality/advisor-offices`: the offices the advisors' directory
//!   knows, to choose from.
//!
//! Each change is audited before it holds, by the person's link or offices
//! (`person/<account>/advisor`, `…/offices`), never a code or an office, as
//! `quality:LinkAdvisors`: the core keeps in its chain only a module's own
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

use crate::advisor_links::{link, Linker};

pub const MANAGE: &str = "admin:ManageUsers";
/// The module's own action for the same, and the one audited.
pub const LINK: &str = "quality:LinkAdvisors";
/// The longest advisor code or office, in characters.
const MAX_NAME: usize = 64;
/// The most offices one supervisor holds.
const MAX_OFFICES: usize = 500;

/// The routes.
pub fn routes(linker: Arc<Linker>) -> Router {
    Router::new()
        .route(
            "/quality/people/{account}/advisor",
            get(read).put(set).delete(unset),
        )
        .route("/quality/people/{account}/offices", put(set_offices))
        .route("/quality/advisor-offices", get(offices))
        .with_state(linker)
}

/// The routes' OpenAPI paths and schemas.
#[derive(Debug, OpenApi)]
#[openapi(
    paths(read, set, unset, set_offices, offices),
    components(schemas(AdvisorLinkOut, AdvisorBody, OfficesBody, OfficesOut, LinkRefusal)),
    tags((name = "advisors", description = "A person's advisor link and supervised offices")),
)]
pub struct AdvisorLinksDoc;

/// A person's advisor link and the offices they supervise.
#[derive(Debug, Serialize, ToSchema)]
pub struct AdvisorLinkOut {
    /// The advisor code; none when unlinked.
    pub advisor: Option<String>,
    /// `email` (matched with the advisors' directory), `admin` (an
    /// administrator's override) or `none`.
    pub source: String,
    /// The offices an office supervisor reads, by name.
    pub offices: Vec<String>,
}

/// An administrator's override: an advisor code, or none to link to none.
#[derive(Debug, Deserialize, ToSchema)]
pub struct AdvisorBody {
    pub advisor: Option<String>,
}

/// The offices a person supervises, every one.
#[derive(Debug, Deserialize, ToSchema)]
pub struct OfficesBody {
    pub offices: Vec<String>,
}

/// The offices the advisors' directory knows.
#[derive(Debug, Serialize, ToSchema)]
pub struct OfficesOut {
    pub offices: Vec<String>,
}

/// Why a change is refused: `forbidden`, `not_found`, `advisor` or
/// `offices`.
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
    tracing::error!("advisor links: {what}");
    Refused(StatusCode::INTERNAL_SERVER_ERROR, "internal")
}

const FORBIDDEN: Refused = Refused(StatusCode::FORBIDDEN, "forbidden");
const NOT_FOUND: Refused = Refused(StatusCode::NOT_FOUND, "not_found");

/// A code or office: trimmed, 1 to [`MAX_NAME`] characters.
fn name(raw: &str) -> Option<String> {
    let t = raw.trim();
    (!t.is_empty() && t.chars().count() <= MAX_NAME).then(|| t.to_string())
}

/// The offices as given: each a name, each once, at most [`MAX_OFFICES`].
pub fn checked_offices(raw: &[String]) -> Option<Vec<String>> {
    if raw.len() > MAX_OFFICES {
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

async fn out(linker: &Linker, account: &str) -> Result<AdvisorLinkOut, Refused> {
    let l = link(linker.pool(), account).await.map_err(internal)?;
    let offices: Vec<String> = sqlx::query_scalar(
        "SELECT office FROM quality.supervisor_offices WHERE account = $1 ORDER BY office",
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
    Ok(AdvisorLinkOut {
        advisor: l.and_then(|l| l.advisor),
        source: source.into(),
        offices,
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

/// A person's advisor link and supervised offices.
#[utoipa::path(get, path = "/quality/people/{account}/advisor", operation_id = "quality_person_advisor", tag = "advisors",
    params(("account" = String, Path)),
    responses((status = 200, body = AdvisorLinkOut), (status = 401), (status = 403),
        (status = 404, body = LinkRefusal)))]
async fn read(
    State(linker): State<Arc<Linker>>,
    Extension(caller): Extension<Caller>,
    Path(account): Path<String>,
) -> Result<Json<AdvisorLinkOut>, Refused> {
    allowed(&linker, &caller, &account).await?;
    Ok(Json(out(&linker, &account).await?))
}

/// Overrides a person's advisor link, audited.
#[utoipa::path(put, path = "/quality/people/{account}/advisor", operation_id = "quality_set_person_advisor", tag = "advisors",
    params(("account" = String, Path)),
    request_body = AdvisorBody,
    responses((status = 200, body = AdvisorLinkOut), (status = 401), (status = 403),
        (status = 404, body = LinkRefusal), (status = 422, body = LinkRefusal)))]
async fn set(
    State(linker): State<Arc<Linker>>,
    Extension(caller): Extension<Caller>,
    Path(account): Path<String>,
    Json(body): Json<AdvisorBody>,
) -> Result<Json<AdvisorLinkOut>, Refused> {
    allowed(&linker, &caller, &account).await?;
    let advisor = match &body.advisor {
        Some(a) => Some(name(a).ok_or(Refused(StatusCode::UNPROCESSABLE_ENTITY, "advisor"))?),
        None => None,
    };
    let mut tx = linker.pool().begin().await.map_err(internal)?;
    sqlx::query(
        "INSERT INTO quality.person_advisors (account, advisor, source) VALUES ($1, $2, 'admin') \
         ON CONFLICT (account) DO UPDATE \
         SET advisor = EXCLUDED.advisor, source = 'admin', updated_at = now()",
    )
    .bind(&account)
    .bind(&advisor)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    audited(&caller, format!("person/{account}/advisor")).await?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(out(&linker, &account).await?))
}

/// Removes an administrator's override: the person is linked by e-mail
/// again, audited.
#[utoipa::path(delete, path = "/quality/people/{account}/advisor", operation_id = "quality_unset_person_advisor", tag = "advisors",
    params(("account" = String, Path)),
    responses((status = 200, body = AdvisorLinkOut), (status = 401), (status = 403),
        (status = 404, body = LinkRefusal)))]
async fn unset(
    State(linker): State<Arc<Linker>>,
    Extension(caller): Extension<Caller>,
    Path(account): Path<String>,
) -> Result<Json<AdvisorLinkOut>, Refused> {
    allowed(&linker, &caller, &account).await?;
    let mut tx = linker.pool().begin().await.map_err(internal)?;
    sqlx::query("DELETE FROM quality.person_advisors WHERE account = $1 AND source = 'admin'")
        .bind(&account)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    audited(&caller, format!("person/{account}/advisor")).await?;
    tx.commit().await.map_err(internal)?;
    linker.relink(&account).await.map_err(internal)?;
    Ok(Json(out(&linker, &account).await?))
}

/// Replaces the offices a person supervises, audited.
#[utoipa::path(put, path = "/quality/people/{account}/offices", operation_id = "quality_set_person_offices", tag = "advisors",
    params(("account" = String, Path)),
    request_body = OfficesBody,
    responses((status = 200, body = AdvisorLinkOut), (status = 401), (status = 403),
        (status = 404, body = LinkRefusal), (status = 422, body = LinkRefusal)))]
async fn set_offices(
    State(linker): State<Arc<Linker>>,
    Extension(caller): Extension<Caller>,
    Path(account): Path<String>,
    Json(body): Json<OfficesBody>,
) -> Result<Json<AdvisorLinkOut>, Refused> {
    allowed(&linker, &caller, &account).await?;
    let offices = checked_offices(&body.offices)
        .ok_or(Refused(StatusCode::UNPROCESSABLE_ENTITY, "offices"))?;
    let mut tx = linker.pool().begin().await.map_err(internal)?;
    sqlx::query("DELETE FROM quality.supervisor_offices WHERE account = $1")
        .bind(&account)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    for office in &offices {
        sqlx::query("INSERT INTO quality.supervisor_offices (account, office) VALUES ($1, $2)")
            .bind(&account)
            .bind(office)
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
    }
    audited(&caller, format!("person/{account}/offices")).await?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(out(&linker, &account).await?))
}

/// The offices of the advisors' directory, to assign.
#[utoipa::path(get, path = "/quality/advisor-offices", operation_id = "quality_advisor_offices", tag = "advisors",
    responses((status = 200, body = OfficesOut), (status = 401), (status = 403)))]
async fn offices(
    State(linker): State<Arc<Linker>>,
    Extension(caller): Extension<Caller>,
) -> Result<Json<OfficesOut>, Refused> {
    if !caller.can(MANAGE, "*") && !caller.can(LINK, "*") {
        return Err(FORBIDDEN);
    }
    let offices: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT office FROM quality.advisors WHERE office IS NOT NULL ORDER BY office",
    )
    .fetch_all(linker.pool())
    .await
    .map_err(internal)?;
    Ok(Json(OfficesOut { offices }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offices_are_names_each_once() {
        let given = ["  102 ".to_string(), "101".into(), "102".into()];
        assert_eq!(
            checked_offices(&given),
            Some(vec!["101".into(), "102".into()])
        );
        assert_eq!(checked_offices(&[" ".into()]), None);
        assert_eq!(checked_offices(&["x".repeat(MAX_NAME + 1)]), None);
        assert_eq!(
            checked_offices(&vec!["1".to_string(); MAX_OFFICES + 1]),
            None
        );
    }
}

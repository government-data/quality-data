//! Campaigns in Rules (decision 0098, point 8 and rulings 5 to 7), in the
//! module's `user_router`:
//!
//! - `GET /quality/campaigns`: every campaign, behind `quality:ViewRules`;
//! - `POST /quality/campaigns`, `PUT|DELETE /quality/campaigns/{id}`: a
//!   draft made, changed or deleted, behind `quality:EditRules` on each of
//!   its datasets' `catalog/<dataset>`;
//! - `GET /quality/campaigns/{id}`: one, with its notifications' counts
//!   and the advisors not notified (`campaigns_view`);
//! - `GET /quality/campaigns/{id}/approval`: what approving would do: the
//!   advisors it targets, those it cannot notify, the accounts it invites;
//! - `POST /quality/campaigns/{id}/approve`: approved by a steward
//!   (`quality:ApproveRules` on each dataset, as a draft of rules is), and
//!   each targeted active advisor without an account invited;
//! - `POST /quality/campaigns/{id}/withdraw`: an approved campaign
//!   withdrawn by a steward (`quality:ApproveRules` on each dataset), with
//!   a reason: it notifies no more, its queued e-mails are not sent, its
//!   progress is no longer written; it stays, with what it did.
//!
//! Every change is audited on `campaign/<id>` before it holds.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use contracts::{AuditEntry, Caller, Change};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use utoipa::{OpenApi, ToSchema};
use uuid::Uuid;

use crate::campaigns::accounts::Accounts;
use crate::campaigns::store::{self, StoreError, Stored};
use crate::campaigns::{AdvisorScope, Campaign, Goal, RuleScope, Schedule};
use crate::campaigns_view::{self, ApprovalOut, CampaignView};
use crate::draft_api::{APPROVE, VIEW};
use crate::edit_api::EDIT;

/// What the routes use: the store and the platform's accounts.
#[derive(Clone)]
pub struct CampaignServices {
    pub pool: PgPool,
    pub accounts: Arc<dyn Accounts>,
    /// The catalog's `main`, to count the rules a campaign follows
    /// (decision 0105); none: it is not approved.
    pub catalog: Option<Arc<dyn crate::catalog::Catalog>>,
}

impl std::fmt::Debug for CampaignServices {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CampaignServices").finish_non_exhaustive()
    }
}

/// The routes.
pub fn routes(services: CampaignServices) -> Router {
    Router::new()
        .route("/quality/campaigns", get(list).post(create))
        .route(
            "/quality/campaigns/{id}",
            get(campaigns_view::read).put(update).delete(remove),
        )
        .route(
            "/quality/campaigns/{id}/approval",
            get(campaigns_view::approval),
        )
        .route("/quality/campaigns/{id}/approve", post(approve))
        .route("/quality/campaigns/{id}/withdraw", post(withdraw))
        .route("/quality/campaign-advisors", get(campaigns_view::directory))
        .with_state(services)
}

/// The routes' OpenAPI paths and schemas.
#[derive(Debug, OpenApi)]
#[openapi(
    paths(list, create, update, remove, approve, withdraw, campaigns_view::read, campaigns_view::approval,
        campaigns_view::directory),
    components(schemas(Campaign, RuleScope, AdvisorScope, Goal, Schedule,
        crate::campaigns::Every, CampaignOut, Withdrawal, CampaignList, CampaignView, ApprovalOut,
        campaigns_view::Deliveries, campaigns_view::NotNotified, CampaignRefusal,
        campaigns_view::Directory, campaigns_view::Office, campaigns_view::DirectoryAdvisor)),
    tags((name = "campaigns", description = "Campaigns that notify advisors of their quality")),
)]
pub struct CampaignsDoc;

/// A campaign as stored, with its state and who made and approved it.
#[derive(Debug, Serialize, ToSchema)]
pub struct CampaignOut {
    pub id: String,
    #[serde(flatten)]
    pub campaign: Campaign,
    /// `draft`, `approved` or `withdrawn`.
    pub state: String,
    pub created_by: String,
    pub created_at: String,
    pub updated_by: String,
    pub updated_at: String,
    pub approved_by: Option<String>,
    pub approved_at: Option<String>,
    pub withdrawn_by: Option<String>,
    pub withdrawn_at: Option<String>,
    pub withdrawn_reason: Option<String>,
}

impl From<Stored> for CampaignOut {
    fn from(s: Stored) -> Self {
        Self {
            id: s.id.to_string(),
            campaign: s.campaign,
            state: s.state.as_str().into(),
            created_by: s.created_by,
            created_at: s.created_at.to_rfc3339(),
            updated_by: s.updated_by,
            updated_at: s.updated_at.to_rfc3339(),
            approved_by: s.approved_by,
            approved_at: s.approved_at.map(|t| t.to_rfc3339()),
            withdrawn_by: s.withdrawn_by,
            withdrawn_at: s.withdrawn_at.map(|t| t.to_rfc3339()),
            withdrawn_reason: s.withdrawn_reason,
        }
    }
}

/// Every campaign.
#[derive(Debug, Serialize, ToSchema)]
pub struct CampaignList {
    pub campaigns: Vec<CampaignOut>,
}

/// Why a request is refused: `forbidden`, `not_found`, `not_draft`,
/// `not_approved`, `name_taken`, `mail_unavailable`, or the field at fault
/// (`reason` withdrawing one) (`name`,
/// `datasets`, `rules`, `advisors`, `ends_on`, `goal`, `schedule`).
#[derive(Debug, Serialize, ToSchema)]
pub struct CampaignRefusal {
    pub error: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Refused(pub StatusCode, pub &'static str);

impl IntoResponse for Refused {
    fn into_response(self) -> Response {
        crate::refusal::refuse(self.0, self.1)
    }
}

pub(crate) fn internal(what: impl std::fmt::Display) -> Refused {
    tracing::error!("campaigns: {what}");
    Refused(StatusCode::INTERNAL_SERVER_ERROR, "internal")
}

pub(crate) const FORBIDDEN: Refused = Refused(StatusCode::FORBIDDEN, "forbidden");
pub(crate) const NOT_FOUND: Refused = Refused(StatusCode::NOT_FOUND, "not_found");

fn refused(e: StoreError) -> Refused {
    match e {
        StoreError::NotFound => NOT_FOUND,
        StoreError::NotDraft => Refused(StatusCode::CONFLICT, "not_draft"),
        StoreError::NotApproved => Refused(StatusCode::CONFLICT, "not_approved"),
        StoreError::NotWithdrawn => Refused(StatusCode::CONFLICT, "not_withdrawn"),
        StoreError::NameTaken => Refused(StatusCode::CONFLICT, "name_taken"),
        StoreError::Database(e) => internal(e),
    }
}

/// Whether the caller may do `action` on every one of `datasets`' rules.
pub(crate) fn may(caller: &Caller, action: &str, datasets: &[String]) -> bool {
    !datasets.is_empty()
        && datasets
            .iter()
            .all(|d| caller.can(action, &format!("catalog/{d}")))
}

/// The campaign `id` (a UUID), or not found.
pub(crate) async fn stored(pool: &PgPool, id: &str) -> Result<Stored, Refused> {
    let id = Uuid::parse_str(id).map_err(|_| NOT_FOUND)?;
    store::get(pool, id)
        .await
        .map_err(internal)?
        .ok_or(NOT_FOUND)
}

pub(crate) async fn audited(
    caller: &Caller,
    action: &'static str,
    id: Uuid,
    change: Change,
) -> Result<(), Refused> {
    caller
        .audit(AuditEntry {
            action,
            resource: format!("campaign/{id}"),
            change,
        })
        .await
        .map_err(|e| internal(format!("audit: {e}")))
}

fn checked(body: Campaign) -> Result<Campaign, Refused> {
    body.checked()
        .map_err(|e| Refused(StatusCode::UNPROCESSABLE_ENTITY, e.0))
}

/// Every campaign, the newest first.
#[utoipa::path(get, path = "/quality/campaigns", operation_id = "quality_campaigns", tag = "campaigns",
    responses((status = 200, body = CampaignList), (status = 401), (status = 403)))]
async fn list(
    State(s): State<CampaignServices>,
    Extension(caller): Extension<Caller>,
) -> Result<Json<CampaignList>, Refused> {
    if !caller.can_some(VIEW) {
        return Err(FORBIDDEN);
    }
    let all = store::list(&s.pool).await.map_err(internal)?;
    // Only the campaigns the caller may read, as `GET /quality/campaigns/{id}`
    // decides it: viewing every one of its datasets' rules.
    Ok(Json(CampaignList {
        campaigns: all
            .into_iter()
            .filter(|c| may(&caller, VIEW, &c.campaign.datasets))
            .map(CampaignOut::from)
            .collect(),
    }))
}

/// A new draft, audited.
#[utoipa::path(post, path = "/quality/campaigns", operation_id = "quality_create_campaign", tag = "campaigns",
    request_body = Campaign,
    responses((status = 201, body = CampaignOut), (status = 401), (status = 403),
        (status = 409, body = CampaignRefusal), (status = 422, body = CampaignRefusal)))]
async fn create(
    State(s): State<CampaignServices>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<Campaign>,
) -> Result<(StatusCode, Json<CampaignOut>), Refused> {
    let c = checked(body)?;
    if !may(&caller, EDIT, &c.datasets) {
        return Err(FORBIDDEN);
    }
    let mut tx = s.pool.begin().await.map_err(internal)?;
    let id = store::create(&mut tx, &c, &caller.account)
        .await
        .map_err(refused)?;
    audited(&caller, EDIT, id, Change::Created).await?;
    tx.commit().await.map_err(internal)?;
    let out = stored(&s.pool, &id.to_string()).await?;
    Ok((StatusCode::CREATED, Json(out.into())))
}

/// A draft changed, audited. The caller may edit the rules of both its
/// datasets before and after.
#[utoipa::path(put, path = "/quality/campaigns/{id}", operation_id = "quality_update_campaign", tag = "campaigns",
    params(("id" = String, Path)), request_body = Campaign,
    responses((status = 200, body = CampaignOut), (status = 401), (status = 403),
        (status = 404, body = CampaignRefusal), (status = 409, body = CampaignRefusal),
        (status = 422, body = CampaignRefusal)))]
async fn update(
    State(s): State<CampaignServices>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<String>,
    Json(body): Json<Campaign>,
) -> Result<Json<CampaignOut>, Refused> {
    let before = stored(&s.pool, &id).await?;
    let c = checked(body)?;
    if !may(&caller, EDIT, &before.campaign.datasets) || !may(&caller, EDIT, &c.datasets) {
        return Err(FORBIDDEN);
    }
    let mut tx = s.pool.begin().await.map_err(internal)?;
    store::update(&mut tx, before.id, &c, &caller.account)
        .await
        .map_err(refused)?;
    audited(&caller, EDIT, before.id, Change::Changed).await?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(stored(&s.pool, &id).await?.into()))
}

/// A campaign deleted, audited: a draft by whoever edits its rules; a
/// withdrawn one (a test campaign, say) by whoever approves them, with all
/// it kept and its numbers in gold (removed by a job per dataset); an
/// approved one is refused until withdrawn (409 `not_withdrawn`).
#[utoipa::path(delete, path = "/quality/campaigns/{id}", operation_id = "quality_delete_campaign", tag = "campaigns",
    params(("id" = String, Path)),
    responses((status = 204), (status = 401), (status = 403),
        (status = 404, body = CampaignRefusal), (status = 409, body = CampaignRefusal)))]
async fn remove(
    State(s): State<CampaignServices>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<String>,
) -> Result<StatusCode, Refused> {
    let before = stored(&s.pool, &id).await?;
    let datasets = &before.campaign.datasets;
    let action = match before.state.as_str() {
        "draft" => EDIT,
        _ => APPROVE,
    };
    if !may(&caller, action, datasets) {
        return Err(FORBIDDEN);
    }
    let mut tx = s.pool.begin().await.map_err(internal)?;
    match before.state.as_str() {
        "draft" => store::delete(&mut tx, before.id).await,
        _ => store::delete_withdrawn(&mut tx, before.id, datasets).await,
    }
    .map_err(refused)?;
    audited(&caller, action, before.id, Change::Deleted).await?;
    tx.commit().await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}

/// A draft approved by a steward, audited; then each targeted active
/// advisor without an account is invited (each invitation audited). Refused
/// without outgoing mail: a campaign notifies by e-mail.
#[utoipa::path(post, path = "/quality/campaigns/{id}/approve", operation_id = "quality_approve_campaign", tag = "campaigns",
    params(("id" = String, Path)),
    responses((status = 200, body = CampaignView), (status = 401), (status = 403),
        (status = 404, body = CampaignRefusal), (status = 409, body = CampaignRefusal)))]
async fn approve(
    State(s): State<CampaignServices>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<String>,
) -> Result<Json<CampaignView>, Refused> {
    let before = stored(&s.pool, &id).await?;
    if !may(&caller, APPROVE, &before.campaign.datasets) {
        return Err(FORBIDDEN);
    }
    if !s.accounts.mail_configured() {
        return Err(Refused(StatusCode::CONFLICT, "mail_unavailable"));
    }
    if campaigns_view::followed(&s, &before.campaign).await? == 0 {
        return Err(Refused(StatusCode::CONFLICT, "no_followed_rules"));
    }
    let mut tx = s.pool.begin().await.map_err(internal)?;
    store::approve(&mut tx, before.id, &caller.account)
        .await
        .map_err(refused)?;
    audited(&caller, APPROVE, before.id, Change::Approved).await?;
    tx.commit().await.map_err(internal)?;
    crate::campaigns::invite::invite_all(&s, &caller, &before).await?;
    Ok(Json(campaigns_view::view(&s, &id).await?))
}

/// The longest reason a campaign is withdrawn for.
const REASON_MAX: usize = 500;

/// Why an approved campaign is withdrawn.
#[derive(Debug, Deserialize, ToSchema)]
pub struct Withdrawal {
    /// Said to whoever reads the campaign later; 1 to 500 characters.
    pub reason: String,
}

/// An approved campaign withdrawn by a steward, audited: it notifies no
/// more (its queued e-mails are not sent) and its progress is no longer
/// written; the accounts it invited stay (other campaigns may notify them).
#[utoipa::path(post, path = "/quality/campaigns/{id}/withdraw", operation_id = "quality_withdraw_campaign", tag = "campaigns",
    params(("id" = String, Path)), request_body = Withdrawal,
    responses((status = 200, body = CampaignView), (status = 401), (status = 403),
        (status = 404, body = CampaignRefusal), (status = 409, body = CampaignRefusal),
        (status = 422, body = CampaignRefusal)))]
async fn withdraw(
    State(s): State<CampaignServices>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<String>,
    Json(body): Json<Withdrawal>,
) -> Result<Json<CampaignView>, Refused> {
    let before = stored(&s.pool, &id).await?;
    if !may(&caller, APPROVE, &before.campaign.datasets) {
        return Err(FORBIDDEN);
    }
    let reason = body.reason.trim();
    if reason.is_empty() || reason.chars().count() > REASON_MAX {
        return Err(Refused(StatusCode::UNPROCESSABLE_ENTITY, "reason"));
    }
    let mut tx = s.pool.begin().await.map_err(internal)?;
    let dropped = store::withdraw(&mut tx, before.id, &caller.account, reason)
        .await
        .map_err(refused)?;
    audited(&caller, APPROVE, before.id, Change::Changed).await?;
    tx.commit().await.map_err(internal)?;
    tracing::info!(campaign = %before.id, dropped, "campaign withdrawn");
    Ok(Json(campaigns_view::view(&s, &id).await?))
}

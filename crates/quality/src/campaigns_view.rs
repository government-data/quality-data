//! What a campaign shows (decision 0098, ruling 6): its notifications'
//! counts (queued, sent, bounced, failed, not notified), the advisors it
//! cannot notify and why, and how many accounts its approval invited or
//! would invite. Behind `quality:ViewRules` on its datasets.

use std::collections::BTreeMap;

use axum::extract::{Path, State};
use axum::{Extension, Json};
use contracts::Caller;
use serde::Serialize;
use utoipa::ToSchema;

use crate::campaigns::accounts::Account;
use crate::campaigns::targets::{targets, Reach, Target};
use crate::campaigns_api::{
    internal, may, stored, CampaignOut, CampaignServices, Refused, FORBIDDEN,
};
use crate::draft_api::VIEW;

/// The notifications' count by state, every send together.
#[derive(Debug, Default, Serialize, ToSchema, PartialEq, Eq)]
pub struct Deliveries {
    pub queued: i64,
    pub sent: i64,
    pub bounced: i64,
    pub failed: i64,
    pub not_notified: i64,
}

/// An advisor the campaign cannot notify, and why: `no_email`,
/// `inactive`, `unknown` (a code the directory does not know) or
/// `shared_email` (its directory e-mail is also another code's, and nobody
/// is linked to it).
#[derive(Debug, Serialize, ToSchema, PartialEq, Eq)]
pub struct NotNotified {
    pub advisor: String,
    pub reason: String,
}

/// A campaign with its notifications.
#[derive(Debug, Serialize, ToSchema)]
pub struct CampaignView {
    pub campaign: CampaignOut,
    pub deliveries: Deliveries,
    /// How many times it notified (its start, digests, cuts, reminder).
    pub sends: i64,
    /// The advisors targeted now.
    pub advisors: usize,
    pub not_notified: Vec<NotNotified>,
    /// The accounts its approval invited.
    pub invited: i64,
}

/// What approving a draft would do.
#[derive(Debug, Serialize, ToSchema)]
pub struct ApprovalOut {
    /// The advisors it targets.
    pub advisors: usize,
    /// Those it can notify: through their linked person, or at their
    /// directory e-mail.
    pub reachable: usize,
    pub not_notified: Vec<NotNotified>,
    /// The accounts it would invite: reachable advisors nobody is linked
    /// to whose directory e-mail has no account.
    pub to_invite: usize,
    /// The rules of its datasets it follows now (decision 0105): all but
    /// those marked `campaign: false`, of its dimensions. None: it is not
    /// approved.
    pub rules: usize,
}

/// How many rules of the campaign's datasets, as the catalog's `main`
/// compiles them, the campaign follows. A dataset without a mapping or
/// whose rules do not compile counts none (its evaluate refuses them).
pub(crate) async fn followed(
    s: &CampaignServices,
    c: &crate::campaigns::Campaign,
) -> Result<usize, Refused> {
    let catalog = s.catalog.as_deref().ok_or(Refused(
        axum::http::StatusCode::SERVICE_UNAVAILABLE,
        "catalog_not_configured",
    ))?;
    let mut n = 0;
    for dataset in &c.datasets {
        let Some(snapshot) = catalog.snapshot(dataset).await.map_err(internal)? else {
            continue;
        };
        let Ok(mapping) = crate::mapping::Mapping::parse(&snapshot.mapping) else {
            continue;
        };
        let files = snapshot
            .rules
            .iter()
            .map(|r| (r.file.as_str(), r.yaml.as_str()));
        if let Ok(compiled) =
            crate::rules_compile::compile_rules(&mapping.schema(), files, Some(&snapshot.others))
        {
            n += compiled
                .rules
                .iter()
                .filter(|r| c.follows(r.campaign.followed(), r.dimension.name()))
                .count();
        }
    }
    Ok(n)
}

fn unreachable(all: &[Target]) -> Vec<NotNotified> {
    all.iter()
        .filter_map(|t| {
            t.reach.as_ref().err().map(|why| NotNotified {
                advisor: t.advisor.clone(),
                reason: why.as_str().into(),
            })
        })
        .collect()
}

/// The reachable targets nobody is linked to whose directory e-mail has
/// no account: those an approval invites (ruling 7).
pub(crate) fn without_account<'a>(
    all: &'a [Target],
    accounts: &BTreeMap<String, Account>,
) -> Vec<(&'a str, &'a str)> {
    all.iter()
        .filter_map(|t| match &t.reach {
            Ok(Reach::Directory(email)) if !accounts.contains_key(email) => {
                Some((t.advisor.as_str(), email.as_str()))
            }
            _ => None,
        })
        .collect()
}

async fn deliveries(s: &CampaignServices, id: uuid::Uuid) -> Result<Deliveries, Refused> {
    let rows: Vec<(String, i64)> = sqlx::query_as(
        "SELECT state, count(*) FROM quality.campaign_deliveries WHERE campaign = $1 GROUP BY 1",
    )
    .bind(id)
    .fetch_all(&s.pool)
    .await
    .map_err(internal)?;
    let mut d = Deliveries::default();
    for (state, n) in rows {
        match state.as_str() {
            "queued" => d.queued = n,
            "sent" => d.sent = n,
            "bounced" => d.bounced = n,
            "failed" => d.failed = n,
            _ => d.not_notified = n,
        }
    }
    Ok(d)
}

/// The campaign `id` with its notifications.
pub(crate) async fn view(s: &CampaignServices, id: &str) -> Result<CampaignView, Refused> {
    let c = stored(&s.pool, id).await?;
    let all = targets(&s.pool, &c.campaign.advisors)
        .await
        .map_err(internal)?;
    let count = |sql: &'static str| {
        sqlx::query_scalar::<_, i64>(sql)
            .bind(c.id)
            .fetch_one(&s.pool)
    };
    let sends = count("SELECT count(*) FROM quality.campaign_sends WHERE campaign = $1")
        .await
        .map_err(internal)?;
    let invited = count("SELECT count(*) FROM quality.campaign_invitations WHERE campaign = $1")
        .await
        .map_err(internal)?;
    Ok(CampaignView {
        deliveries: deliveries(s, c.id).await?,
        sends,
        advisors: all.len(),
        not_notified: unreachable(&all),
        invited,
        campaign: c.into(),
    })
}

/// A campaign with its notifications' counts and the advisors it does
/// not notify.
#[utoipa::path(get, path = "/quality/campaigns/{id}", operation_id = "quality_campaign", tag = "campaigns",
    params(("id" = String, Path)),
    responses((status = 200, body = CampaignView), (status = 401), (status = 403),
        (status = 404, body = crate::campaigns_api::CampaignRefusal)))]
pub(crate) async fn read(
    State(s): State<CampaignServices>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<String>,
) -> Result<Json<CampaignView>, Refused> {
    let c = stored(&s.pool, &id).await?;
    if !may(&caller, VIEW, &c.campaign.datasets) {
        return Err(FORBIDDEN);
    }
    Ok(Json(view(&s, &id).await?))
}

/// What approving the campaign would do: whom it notifies, whom it cannot,
/// and how many accounts it invites.
#[utoipa::path(get, path = "/quality/campaigns/{id}/approval", operation_id = "quality_campaign_approval", tag = "campaigns",
    params(("id" = String, Path)),
    responses((status = 200, body = ApprovalOut), (status = 401), (status = 403),
        (status = 404, body = crate::campaigns_api::CampaignRefusal)))]
pub(crate) async fn approval(
    State(s): State<CampaignServices>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<String>,
) -> Result<Json<ApprovalOut>, Refused> {
    let c = stored(&s.pool, &id).await?;
    if !may(&caller, VIEW, &c.campaign.datasets) {
        return Err(FORBIDDEN);
    }
    let all = targets(&s.pool, &c.campaign.advisors)
        .await
        .map_err(internal)?;
    let accounts = s.accounts.by_email().await.map_err(internal)?;
    let not_notified = unreachable(&all);
    let rules = followed(&s, &c.campaign).await?;
    Ok(Json(ApprovalOut {
        rules,
        advisors: all.len(),
        reachable: all.len() - not_notified.len(),
        to_invite: without_account(&all, &accounts).len(),
        not_notified,
    }))
}

/// An office of the advisors' directory and how many active advisors it has.
#[derive(Debug, Serialize, ToSchema, PartialEq, Eq, sqlx::FromRow)]
pub struct Office {
    pub office: String,
    pub advisors: i64,
}

/// An advisor of the directory as a campaign chooses it: its code, office
/// and whether it is active. Never its e-mail.
#[derive(Debug, Serialize, ToSchema, PartialEq, Eq, sqlx::FromRow)]
pub struct DirectoryAdvisor {
    pub code: String,
    pub office: Option<String>,
    pub active: bool,
}

/// The directory to choose a campaign's advisors from.
#[derive(Debug, Serialize, ToSchema)]
pub struct Directory {
    pub offices: Vec<Office>,
    pub advisors: Vec<DirectoryAdvisor>,
}

/// The advisors' directory (the last evaluated cut of the advisors'
/// dataset, decision 0098) to choose a campaign's office or advisors from:
/// offices with their active advisors, and every code with its office and
/// state. For whoever edits some dataset's rules.
#[utoipa::path(get, path = "/quality/campaign-advisors", operation_id = "quality_campaign_advisors", tag = "campaigns",
    responses((status = 200, body = Directory), (status = 401), (status = 403)))]
pub(crate) async fn directory(
    State(s): State<CampaignServices>,
    Extension(caller): Extension<Caller>,
) -> Result<Json<Directory>, Refused> {
    if !caller.can_some(crate::edit_api::EDIT) {
        return Err(FORBIDDEN);
    }
    let offices = sqlx::query_as::<_, Office>(
        "SELECT office, count(*) FILTER (WHERE active IS NOT FALSE) AS advisors \
         FROM quality.advisors WHERE office IS NOT NULL GROUP BY office ORDER BY office",
    )
    .fetch_all(&s.pool)
    .await
    .map_err(internal)?;
    let advisors = sqlx::query_as::<_, DirectoryAdvisor>(
        "SELECT code, office, active IS NOT FALSE AS active FROM quality.advisors ORDER BY code",
    )
    .fetch_all(&s.pool)
    .await
    .map_err(internal)?;
    Ok(Json(Directory { offices, advisors }))
}

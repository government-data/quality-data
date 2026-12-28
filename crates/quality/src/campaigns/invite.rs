//! Invitations (decision 0098, ruling 7): when a campaign is approved,
//! each targeted active owner nobody is linked to (by e-mail or an
//! administrator's override) whose directory e-mail has no account gets an
//! invited account (the Owner role, linked by that e-mail), recorded
//! with the campaign and audited. Inactive owners and those without an
//! e-mail are not invited. No e-mail leaves here: the campaign's first
//! one carries the activation link.

use contracts::{AuditEntry, Caller, Change};

use super::store::Stored;
use super::targets::targets;
use crate::campaigns_api::{internal, CampaignServices, Refused};
use crate::campaigns_view::without_account;
use crate::draft_api::APPROVE;

/// Invites the owners of `c` without an account; how many were invited.
/// One that fails is logged (by owner count, never its e-mail) and left
/// for an administrator; the others go on.
pub(crate) async fn invite_all(
    s: &CampaignServices,
    caller: &Caller,
    c: &Stored,
) -> Result<usize, Refused> {
    let all = targets(&s.pool, &c.campaign.owners)
        .await
        .map_err(internal)?;
    let accounts = s.accounts.by_email().await.map_err(internal)?;
    let mut invited = 0;
    let mut failed = 0;
    for (owner, email) in without_account(&all, &accounts) {
        let account = match s.accounts.invite(email).await {
            Ok(account) => account,
            Err(e) => {
                // The owner's code, never the address (sdk decision 0027).
                tracing::warn!(campaign = %c.id, owner, "campaign invitation failed: {e}");
                failed += 1;
                continue;
            }
        };
        sqlx::query(
            "INSERT INTO quality.campaign_invitations (campaign, owner, advisor, account) \
             VALUES ($1, $2, $2, $3) ON CONFLICT DO NOTHING",
        )
        .bind(c.id)
        .bind(owner)
        .bind(&account)
        .execute(&s.pool)
        .await
        .map_err(internal)?;
        caller
            .audit(AuditEntry {
                action: APPROVE,
                resource: format!("campaign/{}/invitation/{account}", c.id),
                change: Change::Created,
            })
            .await
            .map_err(|e| internal(format!("audit: {e}")))?;
        invited += 1;
    }
    tracing::info!(campaign = %c.id, invited, failed, "campaign invitations");
    Ok(invited)
}

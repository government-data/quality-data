//! Sending a campaign's queued e-mails (decision 0098, rulings 6 and 7):
//! rate-limited, each to the person linked to the owner's code at their
//! account's address (an owner nobody is linked to, at its directory
//! e-mail) through the core's mailer, with the owner's numbers and the dashboard's link, or a fresh
//! activation link while the account is pending. Each send, bounce (the
//! mail server refused it) or failure (after its retries) is recorded per
//! owner and campaign and audited. Nothing here logs an e-mail or a
//! code: campaigns and counts only.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

use super::accounts::{Account, Accounts};
use super::digest::{dashboard_path, delegate_copy, digest, Digest, Link, Numbers};
use super::schedule::Occasion;
use super::store::{self, Stored};
use super::targets::{target, Reach};

/// The most attempts of one e-mail before it is a failure.
const MAX_ATTEMPTS: i32 = 5;

/// Why an e-mail did not leave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MailFailure {
    /// The mail server refused it for good (an unknown mailbox): a bounce.
    Rejected,
    /// The address has non-ASCII characters and the mail server does not
    /// take them (no SMTPUTF8): a bounce until the directory corrects it.
    NotAscii,
    /// It may work later.
    Failed,
    /// No outgoing mail is configured.
    Unavailable,
}

/// The core's mailer, rendering a digest as HTML and plain text.
#[async_trait]
pub trait CampaignMail: Send + Sync {
    async fn send(&self, digest: &Digest) -> Result<(), MailFailure>;
}

/// Where each e-mail's outcome is audited (no person sends it).
#[async_trait]
pub trait SendAudit: Send + Sync {
    /// `outcome` (`sent`, `bounced`, `failed`) of `campaign`'s e-mail to
    /// `who`: the owner's account, or its code when it has none.
    async fn delivered(&self, campaign: Uuid, who: &str, outcome: &str) -> Result<(), String>;
}

/// Who sends.
#[derive(Clone)]
pub struct Notifier {
    pub pool: PgPool,
    pub accounts: Arc<dyn Accounts>,
    pub mail: Arc<dyn CampaignMail>,
    pub audit: Arc<dyn SendAudit>,
    /// The installation's public address.
    pub link_base: String,
    /// The most e-mails a minute.
    pub per_minute: u32,
    /// The entity's words for owners and records (decision 0112).
    pub labels: crate::owner_labels::Labels,
}

impl std::fmt::Debug for Notifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Notifier")
            .field("per_minute", &self.per_minute)
            .finish_non_exhaustive()
    }
}

/// A claimed delivery: campaign, key, owner, attempts so far.
type Claimed = (Uuid, String, String, i32);

fn occasion(key: &str) -> Occasion {
    match key.split(':').next() {
        Some("scheduled") => Occasion::Scheduled,
        Some("cut") => Occasion::Cut,
        Some("reminder") => Occasion::Reminder,
        _ => Occasion::Start,
    }
}

/// An owner's numbers in a campaign, every dataset together.
pub async fn numbers(
    pool: &PgPool,
    campaign: Uuid,
    owner: &str,
) -> Result<Option<Numbers>, sqlx::Error> {
    type Row = (i64, Option<f64>, i64, i64, i64, i64, i64);
    let row: Row = sqlx::query_as(
        "SELECT COALESCE(sum(clients), 0)::bigint, \
         100 * sum(icd * clients) / NULLIF(sum(clients) FILTER (WHERE icd IS NOT NULL), 0), \
         COALESCE(sum(open_at_start), 0)::bigint, COALESCE(sum(closed), 0)::bigint, \
         COALESCE(sum(open), 0)::bigint, COALESCE(sum(overdue), 0)::bigint, count(*) \
         FROM quality.campaign_progress WHERE campaign = $1 AND owner = $2",
    )
    .bind(campaign)
    .bind(owner)
    .fetch_one(pool)
    .await?;
    Ok((row.6 > 0).then_some(Numbers {
        clients: row.0,
        score: row.1,
        open_at_start: row.2,
        closed: row.3,
        open: row.4,
        overdue: row.5,
    }))
}

impl Notifier {
    /// Queues what is due at `now`, then sends what is queued, at most a
    /// minute's worth, paced; how many left.
    pub async fn tick(&self, now: DateTime<Utc>) -> Result<usize, String> {
        super::notify::queue_due(&self.pool, now)
            .await
            .map_err(|e| e.to_string())?;
        let per_minute = self.per_minute.max(1);
        let pause = Duration::from_millis(60_000 / u64::from(per_minute));
        let claimed = self.claim(i64::from(per_minute)).await?;
        if claimed.is_empty() {
            return Ok(0);
        }
        let accounts = self.accounts.by_email().await?;
        let mut campaigns: BTreeMap<Uuid, Option<Stored>> = BTreeMap::new();
        let mut sent = 0;
        for (i, row) in claimed.into_iter().enumerate() {
            if i > 0 {
                tokio::time::sleep(pause).await;
            }
            let c = match campaigns.entry(row.0) {
                std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
                std::collections::btree_map::Entry::Vacant(e) => e.insert(
                    store::get(&self.pool, row.0)
                        .await
                        .map_err(|e| e.to_string())?,
                ),
            };
            let Some(c) = c.as_ref() else {
                continue;
            };
            if self.deliver(c, &row, &accounts).await? {
                sent += 1;
            }
        }
        if sent > 0 {
            tracing::info!(sent, "campaign e-mails");
        }
        Ok(sent)
    }

    /// Up to `n` queued deliveries due now, leased for a quarter of an hour
    /// (another replica skips them), each attempt counted.
    async fn claim(&self, n: i64) -> Result<Vec<Claimed>, String> {
        sqlx::query_as(
            "UPDATE quality.campaign_deliveries d \
             SET next_try = now() + interval '15 minutes', attempts = d.attempts + 1, \
             updated_at = now() \
             FROM (SELECT campaign, key, owner FROM quality.campaign_deliveries \
             WHERE state = 'queued' AND next_try <= now() ORDER BY next_try LIMIT $1 \
             FOR UPDATE SKIP LOCKED) q \
             WHERE d.campaign = q.campaign AND d.key = q.key AND d.owner = q.owner \
             RETURNING d.campaign, d.key, d.owner, d.attempts",
        )
        .bind(n)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| e.to_string())
    }

    /// One owner's e-mail; whether it left.
    async fn deliver(
        &self,
        c: &Stored,
        (campaign, key, owner, attempts): &Claimed,
        accounts: &BTreeMap<String, Account>,
    ) -> Result<bool, String> {
        let db = |e: sqlx::Error| e.to_string();
        // Withdrawn while this batch went out: read again before each e-mail.
        let state: Option<String> =
            sqlx::query_scalar("SELECT state FROM quality.campaigns WHERE id = $1")
                .bind(campaign)
                .fetch_optional(&self.pool)
                .await
                .map_err(db)?;
        if state.as_deref() != Some("approved") {
            self.finish(*campaign, key, owner, "not_notified", Some("withdrawn"))
                .await?;
            return Ok(false);
        }
        let to = match target(&self.pool, owner).await.map_err(db)?.reach {
            Ok(Reach::Directory(email)) => {
                let account = accounts.get(&email);
                Ok((email, account))
            }
            // The linked person's account address; gone since: no e-mail.
            Ok(Reach::Linked(id)) => accounts
                .iter()
                .find(|(_, a)| a.id == id)
                .map(|(email, a)| (email.clone(), Some(a)))
                .ok_or("no_email"),
            Err(why) => Err(why.as_str()),
        };
        let (email, account) = match to {
            Ok(to) => to,
            Err(why) => {
                self.finish(*campaign, key, owner, "not_notified", Some(why))
                    .await?;
                return Ok(false);
            }
        };
        let path = dashboard_path(&c.campaign.name);
        let link = match account.filter(|a| a.pending) {
            Some(a) => match self.accounts.activation_link(&a.id, &path).await? {
                Some(url) => Link::Activation(url),
                None => Link::Dashboard(format!("{}{path}", self.link_base)),
            },
            None => Link::Dashboard(format!("{}{path}", self.link_base)),
        };
        let numbers = numbers(&self.pool, *campaign, owner).await.map_err(db)?;
        // The start's numbers asked at a cut already evaluated, one job
        // per dataset: wait for every one, a while (not counted as an
        // attempt), so it does not leave with one dataset's numbers.
        if occasion(key) == Occasion::Start
            && super::notify::progress_pending(&self.pool, *campaign)
                .await
                .map_err(db)?
        {
            self.wait(*campaign, key, owner).await?;
            return Ok(false);
        }
        let words = self.labels.get().await.labels.es;
        let d = digest(&c.campaign, occasion(key), &email, numbers, link, &words);
        let who = account.map_or(owner.as_str(), |a| a.id.as_str());
        match self.mail.send(&d).await {
            Ok(()) => {
                self.finish(*campaign, key, owner, "sent", None).await?;
                self.audit.delivered(*campaign, who, "sent").await?;
                self.copies(*campaign, owner, &d, &path, accounts).await?;
                Ok(true)
            }
            Err(failure @ (MailFailure::Rejected | MailFailure::NotAscii)) => {
                let reason = if failure == MailFailure::NotAscii {
                    "address_not_ascii"
                } else {
                    "rejected"
                };
                // The owner's code, never the address (sdk decision 0027).
                tracing::warn!(campaign = %campaign, owner, reason, "campaign e-mail bounced");
                self.finish(*campaign, key, owner, "bounced", Some(reason))
                    .await?;
                self.audit.delivered(*campaign, who, "bounced").await?;
                self.copies(*campaign, owner, &d, &path, accounts).await?;
                Ok(false)
            }
            Err(why) => {
                let reason = match why {
                    MailFailure::Unavailable => "mail_unavailable",
                    _ => "error",
                };
                if *attempts >= MAX_ATTEMPTS {
                    tracing::error!(campaign = %campaign, owner, reason, attempts, "campaign e-mail failed: given up");
                    self.finish(*campaign, key, owner, "failed", Some(reason))
                        .await?;
                    self.audit.delivered(*campaign, who, "failed").await?;
                } else {
                    tracing::warn!(campaign = %campaign, owner, reason, attempts, "campaign e-mail failed: tried again later");
                    self.retry(*campaign, key, owner, *attempts, reason).await?;
                }
                Ok(false)
            }
        }
    }

    /// A copy of `d` to each live delegate of `owner`, once, when the
    /// owner's own e-mail is done with (sent or bounced): each audited
    /// under the delegate's account, none tried again.
    async fn copies(
        &self,
        campaign: Uuid,
        owner: &str,
        d: &Digest,
        path: &str,
        accounts: &BTreeMap<String, Account>,
    ) -> Result<(), String> {
        let delegates = crate::owner_delegations::delegates_of(&self.pool, owner)
            .await
            .map_err(|e| e.to_string())?;
        for (delegate, until) in delegates {
            let Some((email, _)) = accounts.iter().find(|(_, a)| a.id == delegate) else {
                continue;
            };
            let words = self.labels.get().await.labels.es;
            let copy = delegate_copy(
                d,
                email,
                owner,
                until,
                format!("{}{path}", self.link_base),
                &words,
            );
            let outcome = match self.mail.send(&copy).await {
                Ok(()) => "sent",
                Err(MailFailure::Rejected) => "bounced",
                Err(_) => "failed",
            };
            self.audit.delivered(campaign, &delegate, outcome).await?;
        }
        Ok(())
    }

    async fn finish(
        &self,
        campaign: Uuid,
        key: &str,
        owner: &str,
        state: &str,
        reason: Option<&str>,
    ) -> Result<(), String> {
        sqlx::query(
            "UPDATE quality.campaign_deliveries SET state = $4, reason = $5, updated_at = now() \
             WHERE campaign = $1 AND key = $2 AND owner = $3",
        )
        .bind(campaign)
        .bind(key)
        .bind(owner)
        .bind(state)
        .bind(reason)
        .execute(&self.pool)
        .await
        .map(|_| ())
        .map_err(|e| e.to_string())
    }

    /// Queued again in a minute, the attempt not counted.
    async fn wait(&self, campaign: Uuid, key: &str, owner: &str) -> Result<(), String> {
        sqlx::query(
            "UPDATE quality.campaign_deliveries SET attempts = greatest(attempts - 1, 0), \
             next_try = now() + interval '1 minute', updated_at = now() \
             WHERE campaign = $1 AND key = $2 AND owner = $3",
        )
        .bind(campaign)
        .bind(key)
        .bind(owner)
        .execute(&self.pool)
        .await
        .map(|_| ())
        .map_err(|e| e.to_string())
    }

    /// Queued again after 2^attempts minutes.
    async fn retry(
        &self,
        campaign: Uuid,
        key: &str,
        owner: &str,
        attempts: i32,
        reason: &str,
    ) -> Result<(), String> {
        sqlx::query(
            "UPDATE quality.campaign_deliveries SET reason = $4, \
             next_try = now() + make_interval(mins => $5), updated_at = now() \
             WHERE campaign = $1 AND key = $2 AND owner = $3",
        )
        .bind(campaign)
        .bind(key)
        .bind(owner)
        .bind(reason)
        .bind(1_i32 << attempts.clamp(0, 10))
        .execute(&self.pool)
        .await
        .map(|_| ())
        .map_err(|e| e.to_string())
    }
}

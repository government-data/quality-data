//! The owners and their campaigns (decision 0098) over the core's API
//! (decision 0107):
//!
//! - the people's e-mails for the owner links: the core's accounts
//!   (`/v1/accounts`); a link the module makes by itself, or removes with
//!   its account, is audited in the core's chain;
//! - a campaign's accounts: who has one and whether it is pending, an
//!   invited account with the module's `quality:Owner` policy, and a
//!   fresh activation link (`/v1/accounts/…`);
//! - the campaigns' e-mails, drawn by the core as its notices
//!   (`/v1/mail`), at most `QUALITY_CAMPAIGN_MAILS_PER_MINUTE` a minute
//!   (30), every half minute, each outcome audited.
//!
//! A person is linked again the first time the module sees them after it
//! starts ([`crate::people`]) and as soon as their account is created or
//! its e-mail changes (the core's `core.account.changed`); a deleted account's link and groups go with
//! the core's `core.account.deleted` ([`crate::events_wiring`]), and a
//! sweep at start removes those of accounts deleted before.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use quality::campaigns::accounts::{Account, Accounts};
use quality::campaigns::digest::Digest;
use quality::campaigns::sender::{CampaignMail, MailFailure, Notifier, SendAudit};
use quality::owner_links::{Emails, LinkAudit, Linker};
use quality_store::PgPool;
use reqwest::Method;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::core::{Core, CoreError};

/// The managed policy an invited owner gets (the module's manifest).
const OWNER_POLICY: &str = "quality:Owner";

/// How often the notifier looks for work.
const EVERY: Duration = Duration::from_secs(30);

/// The e-mails a minute when `QUALITY_CAMPAIGN_MAILS_PER_MINUTE` is unset.
const PER_MINUTE: u32 = 30;

/// Every account, as the core lists them: `(id, email, pending)`.
async fn accounts(core: &Core) -> Result<Vec<(String, String, bool)>, String> {
    let v = core.get("/v1/accounts").await.map_err(|e| e.to_string())?;
    Ok(v["accounts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| {
            Some((
                a["id"].as_str()?.to_string(),
                a["email"].as_str()?.to_string(),
                a["pending"].as_bool()?,
            ))
        })
        .collect())
}

struct CoreEmails(Arc<Core>);

/// The accounts' e-mails by id for the files lists (decision 0114), read
/// from the core at most once a minute.
pub(crate) struct CoreAccountNames {
    core: Arc<Core>,
    held: tokio::sync::Mutex<Option<(std::time::Instant, BTreeMap<String, String>)>>,
}

impl CoreAccountNames {
    pub(crate) fn new(core: Arc<Core>) -> Self {
        Self {
            core,
            held: tokio::sync::Mutex::new(None),
        }
    }
}

#[async_trait::async_trait]
impl quality::files::AccountNames for CoreAccountNames {
    async fn emails(&self) -> Result<BTreeMap<String, String>, String> {
        let mut held = self.held.lock().await;
        if let Some((at, m)) = held.as_ref() {
            if at.elapsed() < Duration::from_secs(60) {
                return Ok(m.clone());
            }
        }
        let m: BTreeMap<String, String> = accounts(&self.core)
            .await?
            .into_iter()
            .map(|(id, email, _)| (id, email))
            .collect();
        *held = Some((std::time::Instant::now(), m.clone()));
        Ok(m)
    }
}

#[async_trait::async_trait]
impl Emails for CoreEmails {
    async fn all(&self) -> Result<Vec<(String, String)>, String> {
        Ok(accounts(&self.0)
            .await?
            .into_iter()
            .map(|(id, email, _)| (id, email))
            .collect())
    }

    async fn of(&self, account: &str) -> Result<Option<String>, String> {
        Ok(accounts(&self.0)
            .await?
            .into_iter()
            .find(|(id, _, _)| id == account)
            .map(|(_, email, _)| email))
    }
}

/// An audit entry of the module's own, with no person as its actor unless
/// `by`.
async fn audit(
    core: &Core,
    event: &str,
    by: Option<&str>,
    action: &str,
    resource: String,
) -> Result<(), String> {
    let body = json!({ "event": event, "subject": by, "action": action,
                       "resource": resource, "ip": "quality" });
    core.call(Method::POST, "/v1/audit", Some(&body))
        .await
        .map(|_| ())
        .map_err(|e| e.to_string())
}

struct CoreLinkAudit(Arc<Core>);

#[async_trait::async_trait]
impl LinkAudit for CoreLinkAudit {
    async fn relinked(&self, account: &str) -> Result<(), String> {
        let resource = format!("person/{account}/owner");
        audit(&self.0, "changed", None, "quality:LinkOwners", resource).await
    }

    async fn forgotten(&self, account: &str, what: &str, by: Option<&str>) -> Result<(), String> {
        let resource = format!("person/{account}/{what}");
        audit(&self.0, "deleted", by, "quality:LinkOwners", resource).await
    }
}

/// The linker over the core's accounts, its sweep started.
pub(crate) fn linker(core: &Arc<Core>, pool: &PgPool) -> Arc<Linker> {
    let links = Arc::new(Linker::new(
        pool.clone(),
        Arc::new(CoreEmails(core.clone())),
        Arc::new(CoreLinkAudit(core.clone())),
    ));
    let sweep = links.clone();
    tokio::spawn(async move {
        match sweep.forget_gone().await {
            Ok(0) => {}
            Ok(gone) => tracing::info!(gone, "owner links of deleted accounts removed"),
            Err(e) => tracing::warn!("owner links of deleted accounts: {e}"),
        }
    });
    links
}

/// A campaign's accounts over the core's.
pub(crate) struct CoreAccounts {
    core: Arc<Core>,
    links: Arc<Linker>,
    /// Whether the core's mail is configured, as last asked.
    mail: Arc<AtomicBool>,
}

impl CoreAccounts {
    pub(crate) fn new(core: Arc<Core>, links: Arc<Linker>) -> Arc<Self> {
        let accounts = Arc::new(Self {
            core,
            links,
            mail: Arc::default(),
        });
        let (core, mail) = (accounts.core.clone(), accounts.mail.clone());
        tokio::spawn(async move {
            loop {
                if let Ok(v) = core.get("/v1/mail").await {
                    mail.store(
                        v["configured"].as_bool().unwrap_or(false),
                        Ordering::Relaxed,
                    );
                }
                tokio::time::sleep(Duration::from_secs(60)).await;
            }
        });
        accounts
    }
}

#[async_trait::async_trait]
impl Accounts for CoreAccounts {
    async fn by_email(&self) -> Result<BTreeMap<String, Account>, String> {
        Ok(accounts(&self.core)
            .await?
            .into_iter()
            .map(|(id, email, pending)| (email.to_lowercase(), Account { id, pending }))
            .collect())
    }

    async fn invite(&self, email: &str) -> Result<String, String> {
        let body = json!({ "email": email, "policy": OWNER_POLICY });
        let (_, v) = self
            .core
            .call(Method::POST, "/v1/accounts/invitations", Some(&body))
            .await
            .map_err(|e| e.to_string())?;
        let id = v["id"].as_str().ok_or("an invitation's shape")?.to_string();
        if let Err(e) = self.links.relink(&id).await {
            tracing::warn!("an invited owner's link: {e}");
        }
        Ok(id)
    }

    async fn activation_link(&self, account: &str, next: &str) -> Result<Option<String>, String> {
        let path = format!("/v1/accounts/{account}/activation");
        match self
            .core
            .call(Method::POST, &path, Some(&json!({ "next": next })))
            .await
        {
            Ok((_, v)) => Ok(v["url"].as_str().map(str::to_string)),
            Err(CoreError::Answered(404, _)) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    fn mail_configured(&self) -> bool {
        self.mail.load(Ordering::Relaxed)
    }
}

/// The campaigns' e-mails, drawn by the core.
struct CoreMail(Arc<Core>);

fn notice(d: &Digest) -> Value {
    json!({
        "to": [d.to], "subject": d.subject,
        "notice": { "title": d.title, "badge": d.badge, "paragraphs": d.paragraphs,
                    "facts": d.facts, "action": [d.button.0, d.button.1], "footer": d.footer },
    })
}

#[async_trait::async_trait]
impl CampaignMail for CoreMail {
    async fn send(&self, d: &Digest) -> Result<(), MailFailure> {
        match self
            .0
            .call(Method::POST, "/v1/mail", Some(&notice(d)))
            .await
        {
            Ok(_) => Ok(()),
            Err(CoreError::Answered(409, _)) => Err(MailFailure::Unavailable),
            Err(CoreError::Answered(422, why)) if why == "address_not_ascii" => {
                Err(MailFailure::NotAscii)
            }
            Err(CoreError::Answered(422, _)) => Err(MailFailure::Rejected),
            // The answer may name the address: not logged.
            Err(_) => Err(MailFailure::Failed),
        }
    }
}

/// Each outcome under the campaign: `campaign/<id>/<outcome>/<who>`.
struct CoreSendAudit(Arc<Core>);

#[async_trait::async_trait]
impl SendAudit for CoreSendAudit {
    async fn delivered(&self, campaign: Uuid, who: &str, outcome: &str) -> Result<(), String> {
        // The campaign runs under its steward's approval.
        let resource = format!("campaign/{campaign}/{outcome}/{who}");
        audit(&self.0, "changed", None, "quality:ApproveRules", resource).await
    }
}

/// The installation's public address: the issuer's, without its `/api`.
pub(crate) fn public_url(core: &Core) -> String {
    std::env::var("QUALITY_PUBLIC_URL")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| core.issuer.trim_end_matches("/api").to_string())
}

/// Starts the campaigns' notifier.
pub(crate) fn spawn_notifier(
    core: &Arc<Core>,
    pool: &PgPool,
    accounts: Arc<dyn Accounts>,
    labels: quality::owner_labels::Labels,
) {
    let per_minute = std::env::var("QUALITY_CAMPAIGN_MAILS_PER_MINUTE")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|n| *n > 0)
        .unwrap_or(PER_MINUTE);
    let notifier = Notifier {
        pool: pool.clone(),
        accounts,
        mail: Arc::new(CoreMail(core.clone())),
        audit: Arc::new(CoreSendAudit(core.clone())),
        link_base: public_url(core),
        per_minute,
        labels,
    };
    tokio::spawn(async move {
        loop {
            if let Err(e) = notifier.tick(chrono::Utc::now()).await {
                tracing::warn!("campaign notifier: {e}");
            }
            tokio::time::sleep(EVERY).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_digest_goes_to_the_core_as_a_notice() {
        let d = Digest {
            to: "a@example.com".into(),
            subject: "Asunto".into(),
            badge: "Campaña".into(),
            title: "Diciembre".into(),
            paragraphs: vec!["Uno.".into(), "Dos.".into()],
            facts: vec![("Puntaje".into(), "90,0 (ámbar)".into())],
            button: ("Ver".into(), "https://qd.example.com/d".into()),
            footer: "Pie.".into(),
        };
        let v = notice(&d);
        assert_eq!(v["to"], json!(["a@example.com"]));
        assert_eq!(
            v["notice"]["action"],
            json!(["Ver", "https://qd.example.com/d"])
        );
        assert_eq!(v["notice"]["facts"], json!([["Puntaje", "90,0 (ámbar)"]]));
    }
}

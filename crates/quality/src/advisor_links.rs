//! The link of a person to an advisor code (decision 0098, ruling 1). The
//! evaluate of the advisors' dataset reads its directory (each code with
//! its e-mail, office and state) in pages of values reads; the core keeps
//! the last one in `quality.advisors` and links each person whose e-mail
//! equals one advisor's, compared in lower case: after each page and at
//! the person's sign-in. An administrator's override (`source = 'admin'`)
//! is left alone. When an account is deleted, its link and its supervised
//! offices go with it ([`Linker::forget`]); those of accounts deleted
//! before are swept at start and after each directory page
//! ([`Linker::forget_gone`]). Each link made, changed or removed is
//! audited. Nothing here logs an e-mail or a code: accounts and counts
//! only.

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use sqlx::PgPool;

/// The prefix of the directory's values reads, `advisor_directory_<page>`.
pub const DIRECTORY_READ: &str = "advisor_directory";

/// Whether `mapping` is the advisors' directory: it marks the advisors'
/// e-mail and is keyed by the advisor code alone (what the directory step
/// reads, decision 0098 ruling 8).
pub fn is_directory(mapping: &crate::mapping::Mapping) -> bool {
    mapping.key.len() == 1
        && mapping.fields.values().any(|f| {
            f.value
                .roles
                .contains(&crate::mapping::FieldRole::AdvisorEmail)
        })
}

/// The id of the directory's page `page`.
pub fn directory_page(page: u64) -> String {
    format!("{DIRECTORY_READ}_{page}")
}

/// The people's e-mail addresses, from the platform's accounts.
#[async_trait]
pub trait Emails: Send + Sync {
    /// Every account with its e-mail.
    async fn all(&self) -> Result<Vec<(String, String)>, String>;
    /// One account's e-mail, if it exists.
    async fn of(&self, account: &str) -> Result<Option<String>, String>;
}

/// Where a link the core made by itself is audited (no person made it).
#[async_trait]
pub trait LinkAudit: Send + Sync {
    /// `account`'s advisor link was made, changed or removed by the match.
    async fn relinked(&self, account: &str) -> Result<(), String>;
    /// `account`'s `what` (`advisor` or `offices`) was removed because the
    /// account was deleted, by the admin `by` (none: found by the sweep).
    async fn forgotten(&self, account: &str, what: &str, by: Option<&str>) -> Result<(), String>;
}

/// Who links people to advisors: the store, their e-mails, the audit.
#[derive(Clone)]
pub struct Linker {
    pool: PgPool,
    emails: Arc<dyn Emails>,
    audit: Arc<dyn LinkAudit>,
}

impl std::fmt::Debug for Linker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Linker").finish_non_exhaustive()
    }
}

/// A person's link as stored: its advisor (none: an override to none) and
/// whether an administrator set it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub advisor: Option<String>,
    pub by_admin: bool,
}

/// The advisor `email` links to: the one code whose e-mail it is; none
/// when no code or several have it.
pub fn matched(email: &str, directory: &BTreeMap<String, Vec<String>>) -> Option<String> {
    match directory
        .get(&email.trim().to_lowercase())
        .map(Vec::as_slice)
    {
        Some([code]) => Some(code.clone()),
        _ => None,
    }
}

impl Linker {
    pub fn new(pool: PgPool, emails: Arc<dyn Emails>, audit: Arc<dyn LinkAudit>) -> Self {
        Self {
            pool,
            emails,
            audit,
        }
    }

    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    /// `account`'s e-mail; none if there is no such account.
    pub async fn emails_all(&self) -> Result<Vec<(String, String)>, String> {
        self.emails.all().await
    }

    /// One account's e-mail, if it exists.
    pub async fn email_of(&self, account: &str) -> Result<Option<String>, String> {
        self.emails.of(account).await
    }

    async fn directory(&self) -> Result<BTreeMap<String, Vec<String>>, String> {
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT email, code FROM quality.advisors WHERE email IS NOT NULL ORDER BY code",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|e| e.to_string())?;
        let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (email, code) in rows {
            out.entry(email).or_default().push(code);
        }
        Ok(out)
    }

    /// Every person's link by e-mail, again; how many changed.
    pub async fn relink_all(&self) -> Result<usize, String> {
        let directory = self.directory().await?;
        let current = links(&self.pool).await.map_err(|e| e.to_string())?;
        let mut changed = 0;
        for (account, email) in self.emails.all().await? {
            let want = matched(&email, &directory);
            if self.apply(&account, want, current.get(&account)).await? {
                changed += 1;
            }
        }
        Ok(changed)
    }

    /// One person's link by e-mail, again (at sign-in); whether it changed.
    pub async fn relink(&self, account: &str) -> Result<bool, String> {
        let Some(email) = self.emails.of(account).await? else {
            return Ok(false);
        };
        let directory = self.directory().await?;
        let current = link(&self.pool, account).await.map_err(|e| e.to_string())?;
        self.apply(account, matched(&email, &directory), current.as_ref())
            .await
    }

    /// Removes a deleted `account`'s link and supervised offices, each
    /// audited (`by` the admin who deleted it); whether there were any.
    pub async fn forget(&self, account: &str, by: Option<&str>) -> Result<bool, String> {
        let mut any = false;
        for (what, sql) in [
            (
                "advisor",
                "DELETE FROM quality.person_advisors WHERE account = $1",
            ),
            (
                "offices",
                "DELETE FROM quality.supervisor_offices WHERE account = $1",
            ),
        ] {
            let done = sqlx::query(sql)
                .bind(account)
                .execute(&self.pool)
                .await
                .map_err(|e| e.to_string())?;
            if done.rows_affected() > 0 {
                self.audit.forgotten(account, what, by).await?;
                any = true;
            }
        }
        Ok(any)
    }

    /// The links and offices of accounts that no longer exist, removed;
    /// how many accounts. With no account at all (the list failed to say),
    /// nothing is removed.
    pub async fn forget_gone(&self) -> Result<usize, String> {
        let live: std::collections::BTreeSet<String> = self
            .emails
            .all()
            .await?
            .into_iter()
            .map(|(a, _)| a)
            .collect();
        if live.is_empty() {
            return Ok(0);
        }
        let held: Vec<String> = sqlx::query_scalar(
            "SELECT account FROM quality.person_advisors \
             UNION SELECT account FROM quality.supervisor_offices",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|e| e.to_string())?;
        let mut gone = 0;
        for account in held.iter().filter(|a| !live.contains(*a)) {
            if self.forget(account, None).await? {
                gone += 1;
            }
        }
        Ok(gone)
    }

    /// Sets `account`'s link by e-mail to `want`, unless an administrator
    /// set it; audited when it changes.
    async fn apply(
        &self,
        account: &str,
        want: Option<String>,
        now: Option<&Link>,
    ) -> Result<bool, String> {
        if now.is_some_and(|l| l.by_admin) || now.and_then(|l| l.advisor.clone()) == want {
            return Ok(false);
        }
        let q = match &want {
            Some(code) => sqlx::query(
                "INSERT INTO quality.person_advisors (account, advisor, source) \
                 VALUES ($1, $2, 'email') ON CONFLICT (account) DO UPDATE \
                 SET advisor = EXCLUDED.advisor, updated_at = now() \
                 WHERE quality.person_advisors.source = 'email'",
            )
            .bind(account)
            .bind(code),
            None => sqlx::query(
                "DELETE FROM quality.person_advisors WHERE account = $1 AND source = 'email'",
            )
            .bind(account),
        };
        let done = q.execute(&self.pool).await.map_err(|e| e.to_string())?;
        if done.rows_affected() == 0 {
            return Ok(false);
        }
        self.audit.relinked(account).await?;
        Ok(true)
    }
}

/// Every person's link.
pub async fn links(pool: &PgPool) -> Result<BTreeMap<String, Link>, sqlx::Error> {
    let rows: Vec<(String, Option<String>, String)> =
        sqlx::query_as("SELECT account, advisor, source FROM quality.person_advisors")
            .fetch_all(pool)
            .await?;
    Ok(rows
        .into_iter()
        .map(|(account, advisor, source)| {
            let by_admin = source == "admin";
            (account, Link { advisor, by_admin })
        })
        .collect())
}

/// One person's link.
pub async fn link(pool: &PgPool, account: &str) -> Result<Option<Link>, sqlx::Error> {
    let row: Option<(Option<String>, String)> =
        sqlx::query_as("SELECT advisor, source FROM quality.person_advisors WHERE account = $1")
            .bind(account)
            .fetch_optional(pool)
            .await?;
    Ok(row.map(|(advisor, source)| Link {
        advisor,
        by_admin: source == "admin",
    }))
}

/// The advisor codes of `offices`, from the directory.
pub async fn codes_of_offices(pool: &PgPool) -> Result<BTreeMap<String, Vec<String>>, sqlx::Error> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT office, code FROM quality.advisors WHERE office IS NOT NULL ORDER BY code",
    )
    .fetch_all(pool)
    .await?;
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (office, code) in rows {
        out.entry(office).or_default().push(code);
    }
    Ok(out)
}

/// Each office supervisor's offices.
pub async fn supervised_offices(
    pool: &PgPool,
) -> Result<BTreeMap<String, Vec<String>>, sqlx::Error> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT account, office FROM quality.supervisor_offices ORDER BY account, office",
    )
    .fetch_all(pool)
    .await?;
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (account, office) in rows {
        out.entry(account).or_default().push(office);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_email_links_to_its_one_advisor_in_any_case() {
        let mut d = BTreeMap::new();
        d.insert("a1@example.com".to_string(), vec!["5001".to_string()]);
        d.insert(
            "shared@example.com".to_string(),
            vec!["5002".to_string(), "5003".to_string()],
        );
        assert_eq!(matched(" A1@Example.COM", &d), Some("5001".into()));
        assert_eq!(matched("shared@example.com", &d), None, "several codes");
        assert_eq!(matched("other@example.com", &d), None);
    }
}

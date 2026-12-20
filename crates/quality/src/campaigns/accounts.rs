//! The platform's accounts as a campaign needs them (decision 0098,
//! ruling 7): whose e-mail has one and whether it is still pending
//! activation, an invited account for an owner without one, and a fresh
//! activation link for one still pending. `server` implements it over the
//! auth gateway; the module never sees an account's password or session.

use std::collections::BTreeMap;

use async_trait::async_trait;

/// An account as a campaign sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub id: String,
    /// It was invited and has not chosen its password yet.
    pub pending: bool,
}

/// The port.
#[async_trait]
pub trait Accounts: Send + Sync {
    /// Every account by its e-mail, in lower case.
    async fn by_email(&self) -> Result<BTreeMap<String, Account>, String>;

    /// A new invited account for `email`, with the Owner role and no
    /// password; its id. No e-mail leaves: the campaign's carries the link.
    async fn invite(&self, email: &str) -> Result<String, String>;

    /// A fresh activation link for `account` if it is still pending (the
    /// earlier one stops working), which lands on `next` (a path of this
    /// site) once activated; none if it is active.
    async fn activation_link(&self, account: &str, next: &str) -> Result<Option<String>, String>;

    /// Whether outgoing mail is configured.
    fn mail_configured(&self) -> bool;
}

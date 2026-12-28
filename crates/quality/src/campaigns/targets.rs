//! The owners a campaign targets, from the owners' directory
//! (`quality.owners`, decision 0098 ruling 1): all, a group's, or a
//! list of codes. Each one is notified through the person linked to its
//! code (by e-mail or an administrator's override, ruling 1) at that
//! person's account address; an owner nobody is linked to, at its
//! directory e-mail (where ruling 7 invites an account). The others are
//! listed as not notified with why: no e-mail, inactive, a code the
//! directory does not know, or an e-mail the directory gives to several
//! codes (nobody is linked by it, so its person would open an empty
//! dashboard: the directory has to say whose it is, or an administrator
//! links the person). Never silently left out.

use std::collections::{BTreeMap, BTreeSet};

use sqlx::PgPool;

use super::OwnerScope;

/// Why an owner is not notified.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unreachable {
    /// The directory has no e-mail for it.
    NoEmail,
    /// The directory says it is not active.
    Inactive,
    /// The directory does not know the code.
    Unknown,
    /// Nobody is linked to it and its directory e-mail is also another
    /// code's: no person can be linked by it.
    SharedEmail,
}

impl Unreachable {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NoEmail => "no_email",
            Self::Inactive => "inactive",
            Self::Unknown => "unknown",
            Self::SharedEmail => "shared_email",
        }
    }
}

/// How a targeted owner is reached.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reach {
    /// Through the account linked to its code, at that account's address.
    Linked(String),
    /// Nobody is linked to it: at its directory e-mail.
    Directory(String),
}

/// A targeted owner: its code and, if it can be notified, how.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub owner: String,
    pub reach: Result<Reach, Unreachable>,
}

/// The directory's row: code, e-mail, group, state.
type Row = (String, Option<String>, Option<String>, Option<bool>);

/// An e-mail as the directory and the links compare it.
fn normal(email: &str) -> String {
    email.trim().to_lowercase()
}

fn reach(
    email: Option<String>,
    active: Option<bool>,
    linked: Option<&String>,
    shared: &BTreeSet<String>,
) -> Result<Reach, Unreachable> {
    if active == Some(false) {
        return Err(Unreachable::Inactive);
    }
    if let Some(account) = linked {
        return Ok(Reach::Linked(account.clone()));
    }
    let email = email
        .map(|e| normal(&e))
        .filter(|e| !e.is_empty())
        .ok_or(Unreachable::NoEmail)?;
    if shared.contains(&email) {
        return Err(Unreachable::SharedEmail);
    }
    Ok(Reach::Directory(email))
}

/// The e-mails the directory gives to more than one code, as compared.
fn shared_emails(rows: &[Row]) -> BTreeSet<String> {
    let mut codes: BTreeMap<String, usize> = BTreeMap::new();
    for e in rows.iter().filter_map(|r| r.1.as_deref()).map(normal) {
        if !e.is_empty() {
            *codes.entry(e).or_default() += 1;
        }
    }
    codes
        .into_iter()
        .filter(|(_, n)| *n > 1)
        .map(|(e, _)| e)
        .collect()
}

/// The targets of `scope` among the directory's `rows`, by code, each
/// through the account `linked` to its code if there is one.
pub fn select(
    scope: &OwnerScope,
    rows: Vec<Row>,
    linked: &BTreeMap<String, String>,
) -> Vec<Target> {
    let shared = shared_emails(&rows);
    let by_code: BTreeMap<String, Row> = rows.into_iter().map(|r| (r.0.clone(), r)).collect();
    let row = |(code, email, _, active): Row| Target {
        reach: reach(email, active, linked.get(&code), &shared),
        owner: code,
    };
    match scope {
        OwnerScope::All => by_code.into_values().map(row).collect(),
        OwnerScope::Group { group } => by_code
            .into_values()
            .filter(|r| r.2.as_deref() == Some(group.as_str()))
            .map(row)
            .collect(),
        OwnerScope::List { codes } => codes
            .iter()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(|code| match by_code.get(code) {
                Some(r) => row(r.clone()),
                None => Target {
                    owner: code.clone(),
                    reach: Err(Unreachable::Unknown),
                },
            })
            .collect(),
    }
}

/// The account linked to each code: an administrator's override before a
/// match by e-mail, then the first account (several people may be linked
/// to one code; the campaign writes to one).
async fn linked(pool: &PgPool) -> Result<BTreeMap<String, String>, sqlx::Error> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT DISTINCT ON (owner) owner, account FROM quality.person_owners \
         WHERE owner IS NOT NULL ORDER BY owner, source = 'admin' DESC, account",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

/// The targets of `scope` in the directory now, by code.
pub async fn targets(pool: &PgPool, scope: &OwnerScope) -> Result<Vec<Target>, sqlx::Error> {
    let rows: Vec<Row> =
        sqlx::query_as("SELECT code, email, group_code, active FROM quality.owners ORDER BY code")
            .fetch_all(pool)
            .await?;
    Ok(select(scope, rows, &linked(pool).await?))
}

/// One owner's target now (when its e-mail leaves).
pub async fn target(pool: &PgPool, owner: &str) -> Result<Target, sqlx::Error> {
    let scope = OwnerScope::List {
        codes: vec![owner.to_string()],
    };
    let mut all = targets(pool, &scope).await?;
    Ok(all.pop().unwrap_or(Target {
        owner: owner.to_string(),
        reach: Err(Unreachable::Unknown),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows() -> Vec<Row> {
        let r = |c: &str, e: Option<&str>, o: &str, a: Option<bool>| {
            (c.to_string(), e.map(str::to_string), Some(o.to_string()), a)
        };
        vec![
            r("5001", Some(" A@Example.com"), "101", Some(true)),
            r("5002", None, "101", Some(true)),
            r("5003", Some("c@example.com"), "102", Some(false)),
            r("5004", Some("d@example.com"), "102", None),
        ]
    }

    #[test]
    fn all_a_group_or_a_list_each_reachable_or_why_not() {
        let none = BTreeMap::new();
        let all = select(&OwnerScope::All, rows(), &none);
        let reach: Vec<_> = all.iter().map(|t| t.reach.clone()).collect();
        assert_eq!(
            reach,
            [
                Ok(Reach::Directory("a@example.com".to_string())),
                Err(Unreachable::NoEmail),
                Err(Unreachable::Inactive),
                Ok(Reach::Directory("d@example.com".to_string())),
            ]
        );
        let group = select(
            &OwnerScope::Group {
                group: "101".into(),
            },
            rows(),
            &none,
        );
        assert_eq!(group.len(), 2);
        let list = select(
            &OwnerScope::List {
                codes: vec!["5004".into(), "9999".into()],
            },
            rows(),
            &none,
        );
        assert_eq!(list[0].reach, Ok(Reach::Directory("d@example.com".into())));
        assert_eq!(list[1].reach, Err(Unreachable::Unknown));
        assert_eq!(Unreachable::Unknown.as_str(), "unknown");
    }

    #[test]
    fn an_e_mail_of_several_codes_reaches_nobody_until_a_person_is_linked() {
        let r = |c: &str, e: &str| {
            (
                c.to_string(),
                Some(e.to_string()),
                Some("101".to_string()),
                Some(true),
            )
        };
        let rows = vec![
            r("6001", "Same@example.com "),
            r("6002", "same@example.com"),
            r("6003", "own@example.com"),
        ];
        let none = BTreeMap::new();
        let reach: Vec<_> = select(&OwnerScope::All, rows.clone(), &none)
            .into_iter()
            .map(|t| t.reach)
            .collect();
        assert_eq!(
            reach,
            [
                Err(Unreachable::SharedEmail),
                Err(Unreachable::SharedEmail),
                Ok(Reach::Directory("own@example.com".into())),
            ]
        );
        // An administrator linked a person to one of them: reached there.
        let linked: BTreeMap<String, String> = [("6002".to_string(), "acc-9".to_string())].into();
        let reach: Vec<_> = select(&OwnerScope::All, rows, &linked)
            .into_iter()
            .map(|t| t.reach)
            .collect();
        assert_eq!(reach[0], Err(Unreachable::SharedEmail));
        assert_eq!(reach[1], Ok(Reach::Linked("acc-9".into())));
        assert_eq!(Unreachable::SharedEmail.as_str(), "shared_email");
    }

    #[test]
    fn a_linked_person_is_reached_at_their_account_unless_the_owner_is_inactive() {
        let linked: BTreeMap<String, String> =
            [("5001", "acc-1"), ("5002", "acc-2"), ("5003", "acc-3")]
                .into_iter()
                .map(|(c, a)| (c.to_string(), a.to_string()))
                .collect();
        let reach: Vec<_> = select(&OwnerScope::All, rows(), &linked)
            .into_iter()
            .map(|t| t.reach)
            .collect();
        assert_eq!(
            reach,
            [
                Ok(Reach::Linked("acc-1".into())),
                Ok(Reach::Linked("acc-2".into())),
                Err(Unreachable::Inactive),
                Ok(Reach::Directory("d@example.com".into())),
            ]
        );
    }
}

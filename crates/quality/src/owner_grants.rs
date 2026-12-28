//! Who reads which owners' rows in gold (decision 0098, point 5 and
//! rulings 2 and 4), as neutral grants beside the people's
//! ([`crate::people_grants`]): the per-owner tables and views
//! ([`OWNER_GOLD`], each with an `owner` column) get a row filter on
//! `owner`:
//!
//! - `quality:ViewAllOwners` (a global supervisor, and the quality roles
//!   that read every result): every owner's rows, of every dataset;
//! - otherwise, someone who views results keeps their grant as it is (the
//!   owners' rows of the datasets they view);
//! - otherwise `quality:ViewOwnRecords` (an owner) reads the rows of
//!   their own linked code, and `quality:ViewGroupOwners` (a group
//!   supervisor) those of the owners of the groups assigned to them;
//!   unlinked, no row. With `quality:ViewPersonalData` on a client dataset,
//!   an owner also reads its silver rows of those codes (ruling 2), which
//!   Trino reports as every silver read (decision 0089's amendment).
//!
//! The owners' views read each cut's current run ([`RUN_GOLD`]), granted
//! by dataset. Each person's grants name each table once, so the order of
//! Trino's rules does not matter. A code the rules merge would refuse (not
//! `[a-z0-9_]`) is left out and counted in the log, never named.

use std::collections::{BTreeMap, BTreeSet};

use contracts::Grantees;

use crate::job_grants::{is_name, Grant, Privilege, Rows, GOLD};
use crate::layers::namespaces;

pub const VIEW_OWN: &str = "quality:ViewOwnRecords";
pub const VIEW_GROUP: &str = "quality:ViewGroupOwners";
pub const VIEW_ALL: &str = "quality:ViewAllOwners";

/// The per-owner tables and views, each with an `owner` column.
pub const OWNER_GOLD: &[&str] = &[
    "chart_owner_score",
    "chart_owner_fields",
    "chart_owner_timeline",
    "chart_owner_groups",
    "chart_campaign_progress",
    "v_chart_owner_score",
    "v_chart_owner_fields",
    "v_chart_owner_timeline",
    "v_chart_owner_groups",
    "v_chart_campaign_progress",
    "v_owner_group",
];

/// The owners' records to correct (the user's rulings of 2026-12-08):
/// who each failing client is and its record's values, personal data. The
/// owner family (an owner, a group supervisor, a delegate) reads its
/// codes' rows; anyone else only the datasets whose personal data they may
/// see ([`records_grant`]).
pub const RECORDS_GOLD: &[&str] = &["chart_owner_records", "v_chart_owner_records"];

/// The entity's words for its owners (decision 0112), no `owner` column:
/// whoever reads owners' rows reads them, by the owners' datasets.
pub const LABELS_GOLD: &[&str] = &["owner_labels", "v_owner_labels"];

/// What the owners' views read beside them: each cut's current run.
pub const RUN_GOLD: &[&str] = &["run_summary", "current_run"];

/// A dataset with owners' rows: a client dataset (its silver table and
/// owner column, lower case, when it has silver) or the owners' own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnerDataset {
    pub dataset: String,
    pub silver: Option<(String, String)>,
}

/// The owners as the core knows them: the datasets with their rows, each
/// person's linked code, each group supervisor's groups, each group's
/// codes.
#[derive(Debug, Clone, Default)]
pub struct Owners {
    pub datasets: Vec<OwnerDataset>,
    pub links: BTreeMap<String, String>,
    pub groups: BTreeMap<String, Vec<String>>,
    pub group_codes: BTreeMap<String, Vec<String>>,
    /// Each delegate's codes delegated to them now
    /// ([`crate::owner_delegations`]).
    pub delegated: BTreeMap<String, Vec<String>>,
}

/// Who holds which owners' action.
#[derive(Debug, Default)]
pub struct Scopes {
    all: BTreeSet<String>,
    own: BTreeSet<String>,
    group: BTreeSet<String>,
}

impl Scopes {
    /// Asked of the IAM, the actions being global (resource `*`).
    pub async fn of(grantees: &dyn Grantees) -> Result<Self, String> {
        let star = ["*".to_string()];
        let who = |g: Vec<contracts::Grantee>| {
            g.into_iter()
                .filter(|g| !g.resources.is_empty())
                .map(|g| g.account)
                .collect()
        };
        Ok(Self {
            all: who(grantees.allowed(VIEW_ALL, &star).await?),
            own: who(grantees.allowed(VIEW_OWN, &star).await?),
            group: who(grantees.allowed(VIEW_GROUP, &star).await?),
        })
    }

    pub fn reads_all(&self, account: &str) -> bool {
        self.all.contains(account)
    }
}

fn grant(subject: &str, namespace: &str, tables: &[&str], rows: Option<Rows>) -> Grant {
    Grant {
        subject: subject.into(),
        namespace: namespace.into(),
        tables: tables.iter().map(|t| (*t).to_string()).collect(),
        privileges: vec![Privilege::Select],
        rows,
        masked: Vec::new(),
    }
}

fn rows(column: &str, values: Vec<String>) -> Option<Rows> {
    Some(Rows {
        column: column.into(),
        values,
    })
}

/// The datasets `viewed` and those with owners' rows, each once.
fn with_owners(viewed: &[String], owners: &Owners) -> Vec<String> {
    let mut all: BTreeSet<String> = viewed.iter().cloned().collect();
    all.extend(owners.datasets.iter().map(|d| d.dataset.clone()));
    all.into_iter().collect()
}

/// A global supervisor who may view `viewed`: `general` (the people's
/// tables) without the owners' and the runs', by dataset; the runs of
/// those and of the owners' datasets; every owner's rows.
pub fn reading_all(
    subject: &str,
    general: &[&str],
    viewed: &[String],
    owners: &Owners,
) -> Vec<Grant> {
    let mut out = Vec::new();
    let rest: Vec<&str> = general
        .iter()
        .copied()
        .filter(|t| !OWNER_GOLD.contains(t) && !RUN_GOLD.contains(t) && !LABELS_GOLD.contains(t))
        .collect();
    if !viewed.is_empty() {
        out.push(grant(
            subject,
            GOLD,
            &rest,
            rows("dataset", viewed.to_vec()),
        ));
    }
    let runs = rows("dataset", with_owners(viewed, owners));
    out.push(grant(subject, GOLD, RUN_GOLD, runs.clone()));
    out.push(grant(subject, GOLD, LABELS_GOLD, runs));
    out.push(grant(subject, GOLD, OWNER_GOLD, None));
    out
}

/// The codes `account` reads: its own linked one, those delegated to it,
/// and its groups'. A delegation widens what an owner or a group
/// supervisor reads; it gives nothing to anyone else.
fn codes(account: &str, scopes: &Scopes, owners: &Owners) -> Vec<String> {
    let mut out = BTreeSet::new();
    if scopes.own.contains(account) {
        out.extend(owners.links.get(account).cloned());
    }
    if scopes.own.contains(account) || scopes.group.contains(account) {
        out.extend(owners.delegated.get(account).into_iter().flatten().cloned());
    }
    if scopes.group.contains(account) {
        for group in owners.groups.get(account).into_iter().flatten() {
            out.extend(owners.group_codes.get(group).into_iter().flatten().cloned());
        }
    }
    let named: Vec<String> = out.iter().filter(|c| is_name(c)).cloned().collect();
    if named.len() < out.len() {
        tracing::warn!(
            account,
            left_out = out.len() - named.len(),
            "owner codes the rules merge cannot take"
        );
    }
    named
}

/// `subject`'s grant on [`RECORDS_GOLD`]: the rows of the client datasets
/// in `personal` (those whose personal data it may see among those whose
/// every owner's rows it reads: a viewer's datasets, or all for a global
/// supervisor), else, for the owner family, those of its codes, else none.
/// One row filter per table: someone with personal data on a dataset reads
/// that dataset's records, not also their own codes' of another.
pub fn records_grant(
    subject: &str,
    account: &str,
    scopes: &Scopes,
    owners: &Owners,
    personal: Vec<String>,
) -> Grant {
    let clients: Vec<String> = owners
        .datasets
        .iter()
        .filter(|d| d.silver.is_some() && personal.contains(&d.dataset))
        .map(|d| d.dataset.clone())
        .collect();
    let rows = if !clients.is_empty() {
        rows("dataset", clients)
    } else if scopes.own.contains(account) || scopes.group.contains(account) {
        rows("owner", codes(account, scopes, owners))
    } else {
        rows("dataset", Vec::new())
    };
    grant(subject, GOLD, RECORDS_GOLD, rows)
}

/// The datasets `account` may see the personal data of, by name.
pub(crate) fn personal_datasets(
    personal: &BTreeMap<String, Vec<String>>,
    account: &str,
) -> Vec<String> {
    personal
        .get(account)
        .into_iter()
        .flatten()
        .filter_map(|r| r.strip_prefix("pipeline/"))
        .map(str::to_string)
        .collect()
}

/// The grants of those who view no result but read owners (`viewers`
/// already have theirs): an owner's or group supervisor's codes in the
/// owners' tables, the runs of the owners' datasets, and the silver of
/// the client datasets whose personal data they may see (`personal`, by
/// account, as `pipeline/<dataset>` resources).
pub fn owners_only(
    scopes: &Scopes,
    viewers: &BTreeSet<String>,
    owners: &Owners,
    personal: &BTreeMap<String, Vec<String>>,
) -> Vec<Grant> {
    let readers: BTreeSet<&String> = scopes
        .all
        .iter()
        .chain(&scopes.own)
        .chain(&scopes.group)
        .filter(|a| !viewers.contains(*a))
        .collect();
    let mut out = Vec::new();
    for account in readers {
        let subject = format!("person-{account}");
        // Only who reads every owner's rows widens to a dataset's records
        // by its personal data; an owner or group supervisor keeps to
        // their codes' (as their silver).
        let sees = if scopes.reads_all(account) {
            personal_datasets(personal, account)
        } else {
            Vec::new()
        };
        out.push(records_grant(&subject, account, scopes, owners, sees));
        if scopes.reads_all(account) {
            out.extend(reading_all(&subject, &[], &[], owners));
            continue;
        }
        let codes = codes(account, scopes, owners);
        let runs = rows("dataset", with_owners(&[], owners));
        out.push(grant(&subject, GOLD, RUN_GOLD, runs.clone()));
        out.push(grant(&subject, GOLD, LABELS_GOLD, runs));
        out.push(grant(
            &subject,
            GOLD,
            OWNER_GOLD,
            rows("owner", codes.clone()),
        ));
        let sees = personal.get(account);
        for d in &owners.datasets {
            let Some((table, column)) = &d.silver else {
                continue;
            };
            if !sees.is_some_and(|r| r.contains(&format!("pipeline/{}", d.dataset))) {
                continue;
            }
            let [_, silver] = namespaces(&d.dataset);
            out.push(grant(
                &subject,
                &silver,
                &[table.as_str()],
                rows(column, codes.clone()),
            ));
        }
    }
    out
}

#[cfg(test)]
#[path = "owner_grants_tests.rs"]
mod tests;

//! Who reads which advisors' rows in gold (decision 0098, point 5 and
//! rulings 2 and 4), as neutral grants beside the people's
//! ([`crate::people_grants`]): the per-advisor tables and views
//! ([`ADVISOR_GOLD`], each with an `advisor` column) get a row filter on
//! `advisor`:
//!
//! - `quality:ViewAllAdvisors` (a global supervisor, and the quality roles
//!   that read every result): every advisor's rows, of every dataset;
//! - otherwise, someone who views results keeps their grant as it is (the
//!   advisors' rows of the datasets they view);
//! - otherwise `quality:ViewOwnAdvisor` (an advisor) reads the rows of
//!   their own linked code, and `quality:ViewOfficeAdvisors` (an office
//!   supervisor) those of the advisors of the offices assigned to them;
//!   unlinked, no row. With `quality:ViewPersonalData` on a client dataset,
//!   an advisor also reads its silver rows of those codes (ruling 2), which
//!   Trino reports as every silver read (decision 0089's amendment).
//!
//! The advisors' views read each cut's current run ([`RUN_GOLD`]), granted
//! by dataset. Each person's grants name each table once, so the order of
//! Trino's rules does not matter. A code the rules merge would refuse (not
//! `[a-z0-9_]`) is left out and counted in the log, never named.

use std::collections::{BTreeMap, BTreeSet};

use contracts::Grantees;

use crate::job_grants::{is_name, Grant, Privilege, Rows, GOLD};
use crate::layers::namespaces;

pub const VIEW_OWN: &str = "quality:ViewOwnAdvisor";
pub const VIEW_OFFICE: &str = "quality:ViewOfficeAdvisors";
pub const VIEW_ALL: &str = "quality:ViewAllAdvisors";

/// The per-advisor tables and views, each with an `advisor` column.
pub const ADVISOR_GOLD: &[&str] = &[
    "chart_advisor_score",
    "chart_advisor_fields",
    "chart_advisor_timeline",
    "chart_advisor_offices",
    "chart_campaign_progress",
    "v_chart_advisor_score",
    "v_chart_advisor_fields",
    "v_chart_advisor_timeline",
    "v_chart_advisor_offices",
    "v_chart_campaign_progress",
    "v_advisor_office",
];

/// The advisors' records to correct (the user's rulings of 2026-12-08):
/// who each failing client is and its record's values, personal data. The
/// advisor family (an advisor, an office supervisor, a delegate) reads its
/// codes' rows; anyone else only the datasets whose personal data they may
/// see ([`records_grant`]).
pub const RECORDS_GOLD: &[&str] = &["chart_advisor_records", "v_chart_advisor_records"];

/// What the advisors' views read beside them: each cut's current run.
pub const RUN_GOLD: &[&str] = &["run_summary", "current_run"];

/// A dataset with advisors' rows: a client dataset (its silver table and
/// advisor column, lower case, when it has silver) or the advisors' own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdvisorDataset {
    pub dataset: String,
    pub silver: Option<(String, String)>,
}

/// The advisors as the core knows them: the datasets with their rows, each
/// person's linked code, each office supervisor's offices, each office's
/// codes.
#[derive(Debug, Clone, Default)]
pub struct Advisors {
    pub datasets: Vec<AdvisorDataset>,
    pub links: BTreeMap<String, String>,
    pub offices: BTreeMap<String, Vec<String>>,
    pub office_codes: BTreeMap<String, Vec<String>>,
    /// Each delegate's codes delegated to them now
    /// ([`crate::advisor_delegations`]).
    pub delegated: BTreeMap<String, Vec<String>>,
}

/// Who holds which advisors' action.
#[derive(Debug, Default)]
pub struct Scopes {
    all: BTreeSet<String>,
    own: BTreeSet<String>,
    office: BTreeSet<String>,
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
            office: who(grantees.allowed(VIEW_OFFICE, &star).await?),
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
    }
}

fn rows(column: &str, values: Vec<String>) -> Option<Rows> {
    Some(Rows {
        column: column.into(),
        values,
    })
}

/// The datasets `viewed` and those with advisors' rows, each once.
fn with_advisors(viewed: &[String], advisors: &Advisors) -> Vec<String> {
    let mut all: BTreeSet<String> = viewed.iter().cloned().collect();
    all.extend(advisors.datasets.iter().map(|d| d.dataset.clone()));
    all.into_iter().collect()
}

/// A global supervisor who may view `viewed`: `general` (the people's
/// tables) without the advisors' and the runs', by dataset; the runs of
/// those and of the advisors' datasets; every advisor's rows.
pub fn reading_all(
    subject: &str,
    general: &[&str],
    viewed: &[String],
    advisors: &Advisors,
) -> Vec<Grant> {
    let mut out = Vec::new();
    let rest: Vec<&str> = general
        .iter()
        .copied()
        .filter(|t| !ADVISOR_GOLD.contains(t) && !RUN_GOLD.contains(t))
        .collect();
    if !viewed.is_empty() {
        out.push(grant(
            subject,
            GOLD,
            &rest,
            rows("dataset", viewed.to_vec()),
        ));
    }
    let runs = rows("dataset", with_advisors(viewed, advisors));
    out.push(grant(subject, GOLD, RUN_GOLD, runs));
    out.push(grant(subject, GOLD, ADVISOR_GOLD, None));
    out
}

/// The codes `account` reads: its own linked one, those delegated to it,
/// and its offices'. A delegation widens what an advisor or an office
/// supervisor reads; it gives nothing to anyone else.
fn codes(account: &str, scopes: &Scopes, advisors: &Advisors) -> Vec<String> {
    let mut out = BTreeSet::new();
    if scopes.own.contains(account) {
        out.extend(advisors.links.get(account).cloned());
    }
    if scopes.own.contains(account) || scopes.office.contains(account) {
        out.extend(
            advisors
                .delegated
                .get(account)
                .into_iter()
                .flatten()
                .cloned(),
        );
    }
    if scopes.office.contains(account) {
        for office in advisors.offices.get(account).into_iter().flatten() {
            out.extend(
                advisors
                    .office_codes
                    .get(office)
                    .into_iter()
                    .flatten()
                    .cloned(),
            );
        }
    }
    let named: Vec<String> = out.iter().filter(|c| is_name(c)).cloned().collect();
    if named.len() < out.len() {
        tracing::warn!(
            account,
            left_out = out.len() - named.len(),
            "advisor codes the rules merge cannot take"
        );
    }
    named
}

/// `subject`'s grant on [`RECORDS_GOLD`]: the rows of the client datasets
/// in `personal` (those whose personal data it may see among those whose
/// every advisor's rows it reads: a viewer's datasets, or all for a global
/// supervisor), else, for the advisor family, those of its codes, else none.
/// One row filter per table: someone with personal data on a dataset reads
/// that dataset's records, not also their own codes' of another.
pub fn records_grant(
    subject: &str,
    account: &str,
    scopes: &Scopes,
    advisors: &Advisors,
    personal: Vec<String>,
) -> Grant {
    let clients: Vec<String> = advisors
        .datasets
        .iter()
        .filter(|d| d.silver.is_some() && personal.contains(&d.dataset))
        .map(|d| d.dataset.clone())
        .collect();
    let rows = if !clients.is_empty() {
        rows("dataset", clients)
    } else if scopes.own.contains(account) || scopes.office.contains(account) {
        rows("advisor", codes(account, scopes, advisors))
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

/// The grants of those who view no result but read advisors (`viewers`
/// already have theirs): an advisor's or office supervisor's codes in the
/// advisors' tables, the runs of the advisors' datasets, and the silver of
/// the client datasets whose personal data they may see (`personal`, by
/// account, as `pipeline/<dataset>` resources).
pub fn advisors_only(
    scopes: &Scopes,
    viewers: &BTreeSet<String>,
    advisors: &Advisors,
    personal: &BTreeMap<String, Vec<String>>,
) -> Vec<Grant> {
    let readers: BTreeSet<&String> = scopes
        .all
        .iter()
        .chain(&scopes.own)
        .chain(&scopes.office)
        .filter(|a| !viewers.contains(*a))
        .collect();
    let mut out = Vec::new();
    for account in readers {
        let subject = format!("person-{account}");
        // Only who reads every advisor's rows widens to a dataset's records
        // by its personal data; an advisor or office supervisor keeps to
        // their codes' (as their silver).
        let sees = if scopes.reads_all(account) {
            personal_datasets(personal, account)
        } else {
            Vec::new()
        };
        out.push(records_grant(&subject, account, scopes, advisors, sees));
        if scopes.reads_all(account) {
            out.extend(reading_all(&subject, &[], &[], advisors));
            continue;
        }
        let codes = codes(account, scopes, advisors);
        let runs = rows("dataset", with_advisors(&[], advisors));
        out.push(grant(&subject, GOLD, RUN_GOLD, runs));
        out.push(grant(
            &subject,
            GOLD,
            ADVISOR_GOLD,
            rows("advisor", codes.clone()),
        ));
        let sees = personal.get(account);
        for d in &advisors.datasets {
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
#[path = "advisor_grants_tests.rs"]
mod tests;

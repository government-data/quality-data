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
mod tests {
    use async_trait::async_trait;
    use contracts::Grantee;
    use serde_json::{json, Value};

    use super::*;
    use crate::people_grants::{people_grants, PEOPLE_GOLD};
    use crate::rule_test::PERSONAL;

    const SUP: &str = "00000000-0000-0000-0000-00000000000a";
    const ADV: &str = "00000000-0000-0000-0000-00000000000b";
    const OFF: &str = "00000000-0000-0000-0000-00000000000c";
    const NEW: &str = "00000000-0000-0000-0000-00000000000d";
    const VIEWER: &str = "00000000-0000-0000-0000-00000000000e";

    /// SUP supervises every advisor and views `clients`; ADV is an advisor
    /// who may see `clients`' personal data; OFF supervises offices; NEW is
    /// an advisor not linked yet; VIEWER views `clients` and is an advisor.
    struct Iam;

    #[async_trait]
    impl Grantees for Iam {
        async fn allowed(&self, action: &str, r: &[String]) -> Result<Vec<Grantee>, String> {
            let to = |accounts: &[&str]| {
                accounts
                    .iter()
                    .map(|a| Grantee {
                        account: (*a).into(),
                        resources: r.to_vec(),
                    })
                    .collect()
            };
            Ok(match action {
                crate::people_grants::VIEW => to(&[SUP, VIEWER]),
                PERSONAL => to(&[ADV]),
                VIEW_ALL => to(&[SUP]),
                VIEW_OWN => to(&[ADV, NEW, VIEWER]),
                VIEW_OFFICE => to(&[OFF]),
                other => panic!("asked {other}"),
            })
        }
    }

    fn advisors() -> Advisors {
        let mut a = Advisors {
            datasets: vec![
                AdvisorDataset {
                    dataset: "clients".into(),
                    silver: Some(("clients_src".into(), "codadvisor".into())),
                },
                AdvisorDataset {
                    dataset: "advisors".into(),
                    silver: None,
                },
            ],
            ..Advisors::default()
        };
        a.links.insert(ADV.into(), "5001".into());
        a.links.insert(VIEWER.into(), "5009".into());
        a.links.insert(OFF.into(), "Not A Name".into());
        a.offices
            .insert(OFF.into(), vec!["101".into(), "103".into()]);
        a.office_codes
            .insert("101".into(), vec!["5001".into(), "5002".into()]);
        a.office_codes.insert("102".into(), vec!["5003".into()]);
        a
    }

    #[test]
    fn a_delegation_adds_its_codes_to_an_advisor_or_office_supervisor_only() {
        let mut a = advisors();
        for who in [ADV, OFF, NEW] {
            a.delegated.insert(who.into(), vec!["5007".into()]);
        }
        let scopes = Scopes {
            all: BTreeSet::new(),
            own: [ADV.to_string()].into(),
            office: [OFF.to_string()].into(),
        };
        assert_eq!(codes(ADV, &scopes, &a), ["5001", "5007"]);
        assert_eq!(codes(OFF, &scopes, &a), ["5001", "5002", "5007"]);
        assert!(codes(NEW, &scopes, &a).is_empty(), "no advisor action");
    }

    async fn grants_of(account: &str) -> Vec<Value> {
        let datasets = vec!["clients".to_string(), "advisors".to_string()];
        let silver = vec!["clients".to_string()];
        people_grants(&Iam, &datasets, &silver, &advisors())
            .await
            .unwrap()
            .iter()
            .filter(|g| g.subject == format!("person-{account}"))
            .map(|g| serde_json::to_value(g).unwrap())
            .collect()
    }

    #[tokio::test]
    async fn an_advisor_reads_their_own_code_and_its_clients_silver() {
        assert_eq!(
            grants_of(ADV).await,
            [
                json!({"subject": format!("person-{ADV}"), "namespace": "quality_gold",
                    "tables": RUN_GOLD, "privileges": ["SELECT"],
                    "rows": {"column": "dataset", "in": ["advisors", "clients"]}}),
                json!({"subject": format!("person-{ADV}"), "namespace": "quality_gold",
                    "tables": ADVISOR_GOLD, "privileges": ["SELECT"],
                    "rows": {"column": "advisor", "in": ["5001"]}}),
                json!({"subject": format!("person-{ADV}"), "namespace": "clients_silver",
                    "tables": ["clients_src"], "privileges": ["SELECT"],
                    "rows": {"column": "codadvisor", "in": ["5001"]}}),
            ]
        );
    }

    #[tokio::test]
    async fn an_unlinked_advisor_reads_no_row_and_an_office_supervisor_their_offices() {
        let new = grants_of(NEW).await;
        assert_eq!(new.len(), 2);
        assert_eq!(new[1]["rows"], json!({"column": "advisor", "in": []}));
        // Not their own link (not an advisor), and not a code the merge
        // refuses; 103 has no advisor.
        let off = grants_of(OFF).await;
        assert_eq!(off.len(), 2, "no silver without personal data");
        assert_eq!(
            off[1]["rows"],
            json!({"column": "advisor", "in": ["5001", "5002"]})
        );
    }

    #[tokio::test]
    async fn a_global_supervisor_reads_every_advisor_and_a_viewer_keeps_their_grant() {
        let sup = grants_of(SUP).await;
        assert_eq!(sup.len(), 3);
        let general: Vec<String> = serde_json::from_value(sup[0]["tables"].clone()).unwrap();
        assert!(general
            .iter()
            .all(|t| !t.contains("advisor") && !RUN_GOLD.contains(&t.as_str())));
        assert_eq!(
            general.len(),
            PEOPLE_GOLD.len() - ADVISOR_GOLD.len() - RUN_GOLD.len()
        );
        assert_eq!(
            sup[1]["rows"],
            json!({"column": "dataset", "in": ["advisors", "clients"]})
        );
        assert_eq!(sup[2]["tables"], json!(ADVISOR_GOLD));
        assert!(sup[2].get("rows").is_none());
        // A viewer who is also an advisor: their results' grant, as before.
        let viewer = grants_of(VIEWER).await;
        assert_eq!(viewer.len(), 1);
        assert_eq!(viewer[0]["tables"], json!(PEOPLE_GOLD));
        assert_eq!(
            viewer[0]["rows"],
            json!({"column": "dataset", "in": ["clients", "advisors"]})
        );
    }

    #[test]
    fn every_advisor_and_run_table_is_one_people_read() {
        for t in ADVISOR_GOLD.iter().chain(RUN_GOLD) {
            assert!(PEOPLE_GOLD.contains(t), "{t}");
        }
    }
}

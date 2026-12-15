use async_trait::async_trait;
use contracts::Grantee;
use serde_json::{json, Value};

use super::*;
use crate::job_grants::GOLD_WITHOUT_DATASET;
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
            // Their personal data on `clients` does not widen their
            // records past their own code.
            json!({"subject": format!("person-{ADV}"), "namespace": "quality_gold",
                "tables": RECORDS_GOLD, "privileges": ["SELECT"],
                "rows": {"column": "advisor", "in": ["5001"]}}),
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
    assert_eq!(new.len(), 3);
    assert_eq!(new[0]["tables"], json!(RECORDS_GOLD));
    assert_eq!(new[0]["rows"], json!({"column": "advisor", "in": []}));
    assert_eq!(new[2]["rows"], json!({"column": "advisor", "in": []}));
    // Not their own link (not an advisor), and not a code the merge
    // refuses; 103 has no advisor.
    let off = grants_of(OFF).await;
    assert_eq!(off.len(), 3, "no silver without personal data");
    // Their offices' clients' records, personal data or not.
    for at in [0, 2] {
        assert_eq!(
            off[at]["rows"],
            json!({"column": "advisor", "in": ["5001", "5002"]})
        );
    }
}

#[tokio::test]
async fn a_global_supervisor_reads_every_advisor_and_a_viewer_keeps_their_grant() {
    let sup = grants_of(SUP).await;
    assert_eq!(sup.len(), 4);
    // Without personal data, no client's record.
    assert_eq!(sup[0]["tables"], json!(RECORDS_GOLD));
    assert_eq!(sup[0]["rows"], json!({"column": "dataset", "in": []}));
    let sup = &sup[1..];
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
    // Without personal data their records are their own code's.
    let viewer = grants_of(VIEWER).await;
    assert_eq!(viewer.len(), 3);
    assert_eq!(viewer[0]["tables"], json!(RECORDS_GOLD));
    assert_eq!(
        viewer[0]["rows"],
        json!({"column": "advisor", "in": ["5009"]})
    );
    let filtered: Vec<&str> = PEOPLE_GOLD
        .iter()
        .copied()
        .filter(|t| !GOLD_WITHOUT_DATASET.contains(t))
        .collect();
    assert_eq!(viewer[1]["tables"], json!(filtered));
    assert_eq!(
        viewer[1]["rows"],
        json!({"column": "dataset", "in": ["clients", "advisors"]})
    );
    // `v_advisor_office` has no `dataset`: unfiltered, its rows those the
    // viewer's filter on `v_chart_advisor_offices` gives (SECURITY INVOKER).
    assert_eq!(viewer[2]["tables"], json!(["v_advisor_office"]));
    assert!(viewer[2].get("rows").is_none());
}

#[test]
fn records_widen_to_a_dataset_only_by_its_personal_data() {
    let scopes = Scopes {
        all: [SUP.to_string()].into(),
        own: [ADV.to_string()].into(),
        office: BTreeSet::new(),
    };
    let a = advisors();
    let rows = |account: &str, personal: &[&str]| {
        let p = personal.iter().map(|d| (*d).to_string()).collect();
        let g = records_grant("s", account, &scopes, &a, p);
        assert_eq!(g.tables, RECORDS_GOLD);
        serde_json::to_value(g.rows).unwrap()
    };
    // The advisors' own dataset has no silver: never a records' dataset.
    assert_eq!(
        rows(SUP, &["clients", "advisors"]),
        json!({"column": "dataset", "in": ["clients"]})
    );
    assert_eq!(rows(SUP, &[]), json!({"column": "dataset", "in": []}));
    assert_eq!(rows(ADV, &[]), json!({"column": "advisor", "in": ["5001"]}));
    assert_eq!(rows(NEW, &[]), json!({"column": "dataset", "in": []}));
}

#[test]
fn every_advisor_and_run_table_is_one_people_read() {
    for t in ADVISOR_GOLD.iter().chain(RUN_GOLD) {
        assert!(PEOPLE_GOLD.contains(t), "{t}");
    }
}

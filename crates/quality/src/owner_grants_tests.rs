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

/// SUP supervises every owner and views `clients`; ADV is an owner
/// who may see `clients`' personal data; OFF supervises groups; NEW is
/// an owner not linked yet; VIEWER views `clients` and is an owner.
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
            VIEW_GROUP => to(&[OFF]),
            other => panic!("asked {other}"),
        })
    }
}

fn owners() -> Owners {
    let mut a = Owners {
        datasets: vec![
            OwnerDataset {
                dataset: "clients".into(),
                silver: Some(("clients_src".into(), "codowner".into())),
            },
            OwnerDataset {
                dataset: "owners".into(),
                silver: None,
            },
        ],
        ..Owners::default()
    };
    a.links.insert(ADV.into(), "5001".into());
    a.links.insert(VIEWER.into(), "5009".into());
    a.links.insert(OFF.into(), "Not A Name".into());
    a.groups
        .insert(OFF.into(), vec!["101".into(), "103".into()]);
    a.group_codes
        .insert("101".into(), vec!["5001".into(), "5002".into()]);
    a.group_codes.insert("102".into(), vec!["5003".into()]);
    a
}

#[test]
fn a_delegation_adds_its_codes_to_an_owner_or_group_supervisor_only() {
    let mut a = owners();
    for who in [ADV, OFF, NEW] {
        a.delegated.insert(who.into(), vec!["5007".into()]);
    }
    let scopes = Scopes {
        all: BTreeSet::new(),
        own: [ADV.to_string()].into(),
        group: [OFF.to_string()].into(),
    };
    assert_eq!(codes(ADV, &scopes, &a), ["5001", "5007"]);
    assert_eq!(codes(OFF, &scopes, &a), ["5001", "5002", "5007"]);
    assert!(codes(NEW, &scopes, &a).is_empty(), "no owner action");
}

async fn grants_of(account: &str) -> Vec<Value> {
    let datasets = vec!["clients".to_string(), "owners".to_string()];
    let silver = vec!["clients".to_string()];
    people_grants(&Iam, &datasets, &silver, &owners())
        .await
        .unwrap()
        .iter()
        .filter(|g| g.subject == format!("person-{account}"))
        .map(|g| serde_json::to_value(g).unwrap())
        .collect()
}

#[tokio::test]
async fn an_owner_reads_their_own_code_and_its_clients_silver() {
    assert_eq!(
        grants_of(ADV).await,
        [
            // Their personal data on `clients` does not widen their
            // records past their own code.
            json!({"subject": format!("person-{ADV}"), "namespace": "quality_gold",
                "tables": RECORDS_GOLD, "privileges": ["SELECT"],
                "rows": {"column": "owner", "in": ["5001"]}}),
            json!({"subject": format!("person-{ADV}"), "namespace": "quality_gold",
                "tables": RUN_GOLD, "privileges": ["SELECT"],
                "rows": {"column": "dataset", "in": ["clients", "owners"]}}),
            json!({"subject": format!("person-{ADV}"), "namespace": "quality_gold",
                "tables": LABELS_GOLD, "privileges": ["SELECT"],
                "rows": {"column": "dataset", "in": ["clients", "owners"]}}),
            json!({"subject": format!("person-{ADV}"), "namespace": "quality_gold",
                "tables": OWNER_GOLD, "privileges": ["SELECT"],
                "rows": {"column": "owner", "in": ["5001"]}}),
            json!({"subject": format!("person-{ADV}"), "namespace": "clients_silver",
                "tables": ["clients_src"], "privileges": ["SELECT"],
                "rows": {"column": "codowner", "in": ["5001"]}}),
        ]
    );
}

#[tokio::test]
async fn an_unlinked_owner_reads_no_row_and_a_group_supervisor_their_groups() {
    let new = grants_of(NEW).await;
    assert_eq!(new.len(), 4);
    assert_eq!(new[0]["tables"], json!(RECORDS_GOLD));
    assert_eq!(new[0]["rows"], json!({"column": "owner", "in": []}));
    assert_eq!(new[2]["tables"], json!(LABELS_GOLD));
    assert_eq!(new[3]["rows"], json!({"column": "owner", "in": []}));
    // Not their own link (not an owner), and not a code the merge
    // refuses; 103 has no owner.
    let off = grants_of(OFF).await;
    assert_eq!(off.len(), 4, "no silver without personal data");
    // Their groups' clients' records, personal data or not.
    for at in [0, 3] {
        assert_eq!(
            off[at]["rows"],
            json!({"column": "owner", "in": ["5001", "5002"]})
        );
    }
}

#[tokio::test]
async fn a_global_supervisor_reads_every_owner_and_a_viewer_keeps_their_grant() {
    let sup = grants_of(SUP).await;
    assert_eq!(sup.len(), 5);
    // Without personal data, no client's record.
    assert_eq!(sup[0]["tables"], json!(RECORDS_GOLD));
    assert_eq!(sup[0]["rows"], json!({"column": "dataset", "in": []}));
    let sup = &sup[1..];
    let general: Vec<String> = serde_json::from_value(sup[0]["tables"].clone()).unwrap();
    assert!(general
        .iter()
        .all(|t| !t.contains("owner") && !RUN_GOLD.contains(&t.as_str())));
    assert_eq!(
        general.len(),
        PEOPLE_GOLD.len() - OWNER_GOLD.len() - RUN_GOLD.len() - LABELS_GOLD.len()
    );
    assert_eq!(
        sup[1]["rows"],
        json!({"column": "dataset", "in": ["clients", "owners"]})
    );
    assert_eq!(sup[2]["tables"], json!(LABELS_GOLD));
    assert_eq!(sup[3]["tables"], json!(OWNER_GOLD));
    assert!(sup[3].get("rows").is_none());
    // A viewer who is also an owner: their results' grant, as before.
    // Without personal data their records are their own code's.
    let viewer = grants_of(VIEWER).await;
    assert_eq!(viewer.len(), 3);
    assert_eq!(viewer[0]["tables"], json!(RECORDS_GOLD));
    assert_eq!(
        viewer[0]["rows"],
        json!({"column": "owner", "in": ["5009"]})
    );
    let filtered: Vec<&str> = PEOPLE_GOLD
        .iter()
        .copied()
        .filter(|t| !GOLD_WITHOUT_DATASET.contains(t))
        .collect();
    assert_eq!(viewer[1]["tables"], json!(filtered));
    assert_eq!(
        viewer[1]["rows"],
        json!({"column": "dataset", "in": ["clients", "owners"]})
    );
    // `v_owner_group` has no `dataset`: unfiltered, its rows those the
    // viewer's filter on `v_chart_owner_groups` gives (SECURITY INVOKER).
    assert_eq!(viewer[2]["tables"], json!(["v_owner_group"]));
    assert!(viewer[2].get("rows").is_none());
}

#[test]
fn records_widen_to_a_dataset_only_by_its_personal_data() {
    let scopes = Scopes {
        all: [SUP.to_string()].into(),
        own: [ADV.to_string()].into(),
        group: BTreeSet::new(),
    };
    let a = owners();
    let rows = |account: &str, personal: &[&str]| {
        let p = personal.iter().map(|d| (*d).to_string()).collect();
        let g = records_grant("s", account, &scopes, &a, p);
        assert_eq!(g.tables, RECORDS_GOLD);
        serde_json::to_value(g.rows).unwrap()
    };
    // The owners' own dataset has no silver: never a records' dataset.
    assert_eq!(
        rows(SUP, &["clients", "owners"]),
        json!({"column": "dataset", "in": ["clients"]})
    );
    assert_eq!(rows(SUP, &[]), json!({"column": "dataset", "in": []}));
    assert_eq!(rows(ADV, &[]), json!({"column": "owner", "in": ["5001"]}));
    assert_eq!(rows(NEW, &[]), json!({"column": "dataset", "in": []}));
}

#[test]
fn every_owner_and_run_table_is_one_people_read() {
    for t in OWNER_GOLD.iter().chain(RUN_GOLD) {
        assert!(PEOPLE_GOLD.contains(t), "{t}");
    }
}

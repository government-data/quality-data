//! A table's relations from its properties, driven without a socket over a
//! catalog in memory: each reference of the global rules with its `where`
//! and the fields the rules join to it (or none), and on the other side
//! the tables reading it, those the caller may not view only counted.
//! Synthetic names only.

use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Extension;
use contracts::{Access, AuditEntry, AuditTrail, Caller, Module};
use quality::catalog::DatasetMapping;
use quality::draft_api::{Approval, DraftCatalog, DraftFiles, DraftInfo, FileEdit, FileSaved};
use quality::module::QualityModule;
use quality_rules::model::GLOBAL_FILE;
use serde_json::{json, Value};
use tower::ServiceExt;

const LOANS: &str = "dataset: loans\nsource: loans\nkey: [Id]\nfields:\n  \
    Id: { column: id, type: text }\n  Officer: { column: officer, type: text }\n  \
    Branch: { column: branch, type: text }\n";
const LOANS_GLOBALS: &str = "dataset: loans\n\nreferences:\n  \
    officers: { dataset: officers, key: Code }\n  \
    active: { dataset: officers, key: Code, where: \"State = 'A'\" }\n  \
    gone: { dataset: nowhere, key: Id }\n";
const LOANS_OFFICER: &str = "dataset: loans\nrules:\n  \
    - id: L-1\n    field: Officer\n    check: domain\n    in: { reference: \"officers.Code\" }\n";
const OFFICERS: &str = "dataset: officers\nsource: officers\nkey: [Code]\nfields:\n  \
    Code: { column: code, type: text }\n  State: { column: state, type: text }\n";
const BRANCHES: &str = "dataset: branches\nsource: branches\nkey: [Id]\nfields:\n  \
    Id: { column: id, type: text }\n  Head: { column: head, type: text }\n";
const BRANCHES_GLOBALS: &str =
    "dataset: branches\n\nreferences:\n  heads: { dataset: officers, key: Code }\n";

struct Memory;

#[async_trait::async_trait]
impl DraftCatalog for Memory {
    async fn list(&self, _: &str) -> Result<Vec<DraftInfo>, String> {
        Ok(Vec::new())
    }
    async fn read(&self, branch: &str, dataset: &str) -> Result<Option<DraftFiles>, String> {
        if branch != "main" {
            return Ok(None);
        }
        let (mapping, rules): (&str, Vec<(&str, &str)>) = match dataset {
            "loans" => (
                LOANS,
                vec![
                    (GLOBAL_FILE, LOANS_GLOBALS),
                    ("Officer.yaml", LOANS_OFFICER),
                ],
            ),
            "officers" => (OFFICERS, Vec::new()),
            "branches" => (BRANCHES, vec![(GLOBAL_FILE, BRANCHES_GLOBALS)]),
            _ => return Ok(None),
        };
        Ok(Some(DraftFiles {
            commit: "c1".into(),
            mapping: mapping.into(),
            rules: rules
                .into_iter()
                .map(|(f, y)| (f.to_string(), y.to_string()))
                .collect(),
        }))
    }
    async fn mappings(&self) -> Result<Option<Vec<DatasetMapping>>, String> {
        Ok(Some(
            [
                ("loans", LOANS),
                ("officers", OFFICERS),
                ("branches", BRANCHES),
            ]
            .into_iter()
            .map(|(d, y)| DatasetMapping {
                dataset: d.into(),
                yaml: y.into(),
            })
            .collect(),
        ))
    }
    async fn approve(&self, _: &str, _: &str, _: &str) -> Result<Approval, String> {
        unreachable!("not here")
    }
    async fn discard(&self, _: &str) -> Result<bool, String> {
        unreachable!("not here")
    }
    async fn save_file(&self, _: &FileEdit<'_>, _: bool) -> Result<FileSaved, String> {
        unreachable!("not here")
    }
}

/// Views the rules of `loans` and `officers`, not of `branches`.
struct Person;
impl Access for Person {
    fn can(&self, action: &str, resource: &str) -> bool {
        action == "quality:ViewRules"
            && (resource == "catalog/loans" || resource == "catalog/officers")
    }
    fn can_some(&self, action: &str) -> bool {
        action == "quality:ViewRules"
    }
}

#[derive(Default)]
struct Log(Mutex<Vec<AuditEntry>>);
#[async_trait::async_trait]
impl AuditTrail for Log {
    async fn record(&self, _: &Caller, entry: &AuditEntry) -> Result<(), String> {
        self.0.lock().unwrap().push(entry.clone());
        Ok(())
    }
}

async fn get(dataset: &str) -> (StatusCode, Value) {
    let caller = Caller::new(
        "00000000-0000-0000-0000-0000000000a1".into(),
        None,
        "192.0.2.1".into(),
        None,
        Arc::new(Person),
        Arc::new(Log::default()),
    );
    let req = Request::builder()
        .uri(format!("/quality/datasets/{dataset}/relations"))
        .body(Body::empty())
        .unwrap();
    let res = QualityModule::default()
        .with_drafts(Arc::new(Memory))
        .user_router()
        .layer(Extension(caller))
        .oneshot(req)
        .await
        .unwrap();
    let status = res.status();
    let bytes = axum::body::to_bytes(res.into_body(), usize::MAX)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn a_table_lists_its_references_with_the_fields_joined() {
    let (status, out) = get("loans").await;
    assert_eq!(status, StatusCode::OK, "{out}");
    assert_eq!(
        out["references"],
        json!([
            {"name": "active", "dataset": "officers", "key": "Code", "where": "State = 'A'",
             "fields": [], "rules": [], "exists": true, "visible": true},
            {"name": "gone", "dataset": "nowhere", "key": "Id", "where": null,
             "fields": [], "rules": [], "exists": false, "visible": false},
            {"name": "officers", "dataset": "officers", "key": "Code", "where": null,
             "fields": ["Officer"], "rules": ["L-1"], "exists": true, "visible": true},
        ])
    );
    assert_eq!(out["readers"], json!([]));
    assert_eq!(out["hidden_readers"], 0);
}

#[tokio::test]
async fn the_table_read_lists_who_reads_it_and_counts_the_unseen() {
    let (status, out) = get("officers").await;
    assert_eq!(status, StatusCode::OK, "{out}");
    assert_eq!(out["references"], json!([]));
    assert_eq!(
        out["readers"],
        json!([
            {"dataset": "loans", "reference": "active", "key": "Code",
             "where": "State = 'A'", "fields": []},
            {"dataset": "loans", "reference": "officers", "key": "Code",
             "where": null, "fields": ["Officer"]},
        ])
    );
    assert_eq!(out["hidden_readers"], 1);
}

#[tokio::test]
async fn a_table_one_may_not_view_is_refused() {
    let (status, _) = get("branches").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = get("missing").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

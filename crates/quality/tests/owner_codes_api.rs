//! The names an owner code's field goes by, registered on the owners'
//! directory (decision 0112, amendment of 2026-12-28), driven without a
//! socket over a catalog in memory: read with the directory; set on the
//! directory's mapping on `main`, audited; refused to whoever does not
//! manage the directory, for a bad name, and without a directory.
//! Synthetic names only.

use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Extension;
use contracts::{Access, AuditEntry, AuditTrail, Caller, Module};
use quality::catalog::DatasetMapping;
use quality::draft_api::{Approval, DraftCatalog, DraftFiles, DraftInfo, FileEdit, FileSaved};
use quality::draft_catalog::MappingEdit;
use quality::mapping::Mapping;
use quality::module::QualityModule;
use serde_json::{json, Value};
use tower::ServiceExt;

const OFFICERS: &str = "dataset: officers\nsource: officers\nkey: [Code]\nowners:\n  labels:\n    \
    es: { owner: oficial }\nfields:\n  Code: { column: code, type: text }\n";

struct Memory {
    directory: bool,
    saved: Mutex<Vec<(String, String, String)>>,
}

#[async_trait::async_trait]
impl DraftCatalog for Memory {
    async fn list(&self, _: &str) -> Result<Vec<DraftInfo>, String> {
        Ok(Vec::new())
    }
    async fn read(&self, _: &str, _: &str) -> Result<Option<DraftFiles>, String> {
        Ok(None)
    }
    async fn mappings(&self) -> Result<Option<Vec<DatasetMapping>>, String> {
        Ok(Some(if self.directory {
            vec![DatasetMapping {
                dataset: "officers".into(),
                yaml: OFFICERS.into(),
            }]
        } else {
            Vec::new()
        }))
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
    async fn save_mapping(&self, edit: &MappingEdit<'_>, _: bool) -> Result<FileSaved, String> {
        let mut saved = self.saved.lock().unwrap();
        saved.push((edit.branch.into(), edit.dataset.into(), edit.body.into()));
        Ok(FileSaved::Saved(format!("c{}", saved.len() + 1)))
    }
}

/// Views the directory's rules, and manages it when `manages`.
struct Person {
    manages: bool,
}
impl Access for Person {
    fn can(&self, action: &str, resource: &str) -> bool {
        resource == "dataset/officers"
            && (action == "quality:ViewRules"
                || (self.manages && action == "quality:ManageDatasets"))
    }
    fn can_some(&self, action: &str) -> bool {
        self.can(action, "dataset/officers")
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

async fn call(
    memory: &Arc<Memory>,
    log: &Arc<Log>,
    manages: bool,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let caller = Caller::new(
        "00000000-0000-0000-0000-0000000000a1".into(),
        None,
        "192.0.2.1".into(),
        None,
        Arc::new(Person { manages }),
        log.clone(),
    );
    let req = Request::builder()
        .method(if body.is_some() { "PUT" } else { "GET" })
        .uri("/quality/owners/code-fields")
        .header("content-type", "application/json")
        .body(body.map_or_else(Body::empty, |b| Body::from(b.to_string())))
        .unwrap();
    let res = QualityModule::default()
        .with_drafts(memory.clone())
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

fn memory(directory: bool) -> Arc<Memory> {
    Arc::new(Memory {
        directory,
        saved: Mutex::default(),
    })
}

#[tokio::test]
async fn the_names_are_read_with_the_directory_and_set_on_its_mapping() {
    let log = Arc::new(Log::default());
    let m = memory(true);
    let (status, out) = call(&m, &log, false, None).await;
    assert_eq!(status, StatusCode::OK, "{out}");
    assert_eq!(
        out,
        json!({"directory": "officers", "code_fields": [], "may_edit": false})
    );
    let names = json!({"code_fields": ["CodOficial", " Oficial_Cod "]});
    let (status, _) = call(&m, &log, false, Some(names.clone())).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(m.saved.lock().unwrap().is_empty());
    let (status, out) = call(&m, &log, true, Some(names)).await;
    assert_eq!(status, StatusCode::OK, "{out}");
    assert_eq!(out["code_fields"], json!(["CodOficial", "Oficial_Cod"]));
    {
        let saved = m.saved.lock().unwrap();
        let (branch, dataset, body) = &saved[0];
        assert_eq!((branch.as_str(), dataset.as_str()), ("main", "officers"));
        let owners = Mapping::parse(body).unwrap().owners.unwrap();
        assert_eq!(owners.code_fields, ["CodOficial", "Oficial_Cod"]);
        assert_eq!(owners.labels.es.owner.as_deref(), Some("oficial"));
    }
    let entries = log.0.lock().unwrap().clone();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].action, "quality:ManageDatasets");
    assert_eq!(entries[0].resource, "dataset/officers/owners");
    let (status, out) = call(&m, &log, true, Some(json!({"code_fields": ["1x"]}))).await;
    assert_eq!(
        (status, out["error"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("code_fields"))
    );
}

#[tokio::test]
async fn without_a_directory_nothing_is_registered() {
    let log = Arc::new(Log::default());
    let m = memory(false);
    let (status, out) = call(&m, &log, true, None).await;
    assert_eq!(status, StatusCode::OK, "{out}");
    assert_eq!(out["directory"], Value::Null);
    let (status, out) = call(&m, &log, true, Some(json!({"code_fields": ["X"]}))).await;
    assert_eq!(
        (status, out["error"].as_str()),
        (StatusCode::NOT_FOUND, Some("no_owners_directory"))
    );
}

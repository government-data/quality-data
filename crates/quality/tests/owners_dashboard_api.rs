//! A table's link to the owners' dashboard from its properties (decision
//! 0112, ruling 10), driven without a socket over a catalog in memory: the
//! link read from the global rules, the directory and the text fields; a
//! change written on the global rules as a draft (the reference to the
//! directory added), audited; taken out with `null`; refused without a
//! directory, for another directory, a field that is not text, or to whoever
//! may not edit the rules. Synthetic names only.

use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Extension;
use contracts::{Access, AuditEntry, AuditTrail, Caller, Change, Module};
use quality::catalog::DatasetMapping;
use quality::draft_api::{Approval, DraftCatalog, DraftFiles, DraftInfo, FileEdit, FileSaved};
use quality::module::QualityModule;
use quality_rules::model::GLOBAL_FILE;
use serde_json::{json, Value};
use tower::ServiceExt;

const LOANS: &str = "dataset: loans\nsource: loans\nkey: [Id]\nfields:\n  \
    Id: { column: id, type: text }\n  Officer: { column: officer, type: text }\n  \
    Amount: { column: amount, type: number }\n";
const OFFICERS: &str = "dataset: officers\nsource: officers\nkey: [Code]\nowners: { code_fields: [Officer] }\nfields:\n  \
    Code: { column: code, type: text }\n  Mail: { column: mail, type: text, roles: [owner_email] }\n";
const GLOBALS: &str =
    "dataset: loans\n\nreferences:\n  officers: { dataset: officers, key: Code }\n\n\
    owners_dashboard:\n  reference: officers\n  field: Officer\n";

/// `main` has `loans` (with `globals` as its global rules, if any) and,
/// with `directory`, `officers`; the files saved, as (branch, file, body).
struct Memory {
    globals: Option<&'static str>,
    directory: bool,
    /// The directory's mapping (`OFFICERS` unless said).
    officers: &'static str,
    saved: Mutex<Vec<(String, String, String)>>,
}

impl Memory {
    fn new(globals: Option<&'static str>, directory: bool) -> Arc<Self> {
        Self::with_directory(globals, directory, OFFICERS)
    }

    fn with_directory(
        globals: Option<&'static str>,
        directory: bool,
        officers: &'static str,
    ) -> Arc<Self> {
        Arc::new(Self {
            globals,
            directory,
            officers,
            saved: Mutex::default(),
        })
    }
}

#[async_trait::async_trait]
impl DraftCatalog for Memory {
    async fn list(&self, _: &str) -> Result<Vec<DraftInfo>, String> {
        Ok(Vec::new())
    }
    async fn read(&self, branch: &str, dataset: &str) -> Result<Option<DraftFiles>, String> {
        if branch != "main" || dataset != "loans" {
            return Ok(None);
        }
        Ok(Some(DraftFiles {
            commit: "c1".into(),
            mapping: LOANS.into(),
            rules: self
                .globals
                .map(|g| vec![(GLOBAL_FILE.to_string(), g.to_string())])
                .unwrap_or_default(),
        }))
    }
    async fn mappings(&self) -> Result<Option<Vec<DatasetMapping>>, String> {
        let mut all = vec![DatasetMapping {
            dataset: "loans".into(),
            yaml: LOANS.into(),
        }];
        if self.directory {
            all.push(DatasetMapping {
                dataset: "officers".into(),
                yaml: self.officers.into(),
            });
        }
        Ok(Some(all))
    }
    async fn approve(&self, _: &str, _: &str, _: &str) -> Result<Approval, String> {
        unreachable!("not here")
    }
    async fn discard(&self, _: &str) -> Result<bool, String> {
        unreachable!("not here")
    }
    async fn save_file(&self, edit: &FileEdit<'_>, _: bool) -> Result<FileSaved, String> {
        if edit.file != GLOBAL_FILE {
            return Ok(FileSaved::NoFile);
        }
        let mut saved = self.saved.lock().unwrap();
        saved.push((edit.branch.into(), edit.file.into(), edit.body.into()));
        Ok(FileSaved::Saved(format!("c{}", saved.len() + 1)))
    }
}

/// May edit (and view) the rules of `loans`, or only view them.
struct Person {
    edits: bool,
}
impl Access for Person {
    fn can(&self, action: &str, resource: &str) -> bool {
        resource == "catalog/loans"
            && (action == "quality:ViewRules" || (self.edits && action == "quality:EditRules"))
    }
    fn can_some(&self, action: &str) -> bool {
        self.can(action, "catalog/loans")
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
    edits: bool,
    method: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let caller = Caller::new(
        "00000000-0000-0000-0000-0000000000a1".into(),
        None,
        "192.0.2.1".into(),
        None,
        Arc::new(Person { edits }),
        log.clone(),
    );
    let req = Request::builder()
        .method(method)
        .uri("/quality/datasets/loans/owners-dashboard")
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

#[tokio::test]
async fn the_link_the_global_rules_declare_is_read_with_the_directory() {
    let log = Arc::new(Log::default());
    let linked = Memory::new(Some(GLOBALS), true);
    let (status, out) = call(&linked, &log, false, "GET", None).await;
    assert_eq!(status, StatusCode::OK, "{out}");
    assert_eq!(
        out["link"],
        json!({"reference": "officers", "directory": "officers", "key": "Code",
               "field": "Officer", "legacy": false})
    );
    assert_eq!(
        out["directory"],
        json!({"dataset": "officers", "key": "Code"})
    );
    // Only the text fields the directory registers as an owner code's field.
    assert_eq!(out["fields"], json!(["Officer"]));
    assert_eq!(out["code_fields"], json!(["Officer"]));
    assert_eq!(out["is_directory"], false);
    assert_eq!(out["problems"], json!([]));
    // Offered: the global rules read the directory whole by its key.
    assert_eq!(out["available"], true);
    assert_eq!(out["references"], json!(["officers"]));
    // Without a directory: the link has none to point at.
    let alone = Memory::new(Some(GLOBALS), false);
    let (_, out) = call(&alone, &log, false, "GET", None).await;
    assert_eq!(out["directory"], Value::Null);
    assert_eq!(out["problems"], json!(["owner_without_directory"]));
    let none = Memory::new(None, true);
    let (_, out) = call(&none, &log, false, "GET", None).await;
    assert_eq!(out["link"], Value::Null);
    // No rule reads the directory: nothing is offered (decision 0112, as built).
    assert_eq!(out["available"], false);
    assert_eq!(out["references"], json!([]));
    assert_eq!(out["joined"], Value::Null);
}

#[tokio::test]
async fn a_change_is_a_draft_of_the_global_rules_with_the_reference_added() {
    let log = Arc::new(Log::default());
    let memory = Memory::new(None, true);
    let link = json!({"directory": "officers", "field": "Officer"});
    let (status, out) = call(&memory, &log, true, "PUT", Some(link)).await;
    assert_eq!(status, StatusCode::CREATED, "{out}");
    let id = out["id"].as_str().unwrap();
    {
        let saved = memory.saved.lock().unwrap();
        let (branch, file, body) = &saved[0];
        assert_eq!(branch, &format!("proposal/loans/{id}"));
        assert_eq!(file, GLOBAL_FILE);
        assert_eq!(body, GLOBALS);
    }
    let entries = log.0.lock().unwrap().clone();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].action, "quality:EditRules");
    assert_eq!(entries[0].change, Change::Created);
    // Taken out: the reference stays.
    let linked = Memory::new(Some(GLOBALS), true);
    let (status, _) = call(&linked, &log, true, "PUT", Some(Value::Null)).await;
    assert_eq!(status, StatusCode::CREATED);
    let saved = linked.saved.lock().unwrap();
    assert_eq!(
        saved[0].2,
        "dataset: loans\n\nreferences:\n  officers: { dataset: officers, key: Code }\n"
    );
}

#[tokio::test]
async fn what_cannot_be_linked_is_refused() {
    let log = Arc::new(Log::default());
    let memory = Memory::new(None, true);
    let ask = |d: &str, f: &str| Some(json!({"directory": d, "field": f}));
    let (status, _) = call(&memory, &log, false, "PUT", ask("officers", "Officer")).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    for (body, why) in [
        (ask("others", "Officer"), "directory"),
        (ask("officers", "Amount"), "field"),
        (ask("officers", "Nobody"), "field"),
    ] {
        let (status, out) = call(&memory, &log, true, "PUT", body).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(out["error"], why);
    }
    let alone = Memory::new(None, false);
    let (_, out) = call(&alone, &log, true, "PUT", ask("officers", "Officer")).await;
    assert_eq!(out["error"], "no_directory");
    assert!(memory.saved.lock().unwrap().is_empty());
}

/// Two references read the directory whole: both are offered; the field
/// the rules join to one of them is proposed with it, alone and per
/// reference.
#[tokio::test]
async fn each_reference_proposes_the_field_its_rules_join() {
    const TWO: &str = "dataset: loans\n\nreferences:\n  \
        officers: { dataset: officers, key: Code }\n  \
        backups: { dataset: officers, key: Code }\n\nrules:\n  \
        - id: L-1\n    field: Officer\n    check: domain\n    \
        in: { reference: \"officers.Code\" }\n";
    let log = Arc::new(Log::default());
    let memory = Memory::new(Some(TWO), true);
    let (status, out) = call(&memory, &log, false, "GET", None).await;
    assert_eq!(status, StatusCode::OK, "{out}");
    assert_eq!(out["available"], true);
    assert_eq!(out["references"], json!(["backups", "officers"]));
    let join = json!({"field": "Officer", "reference": "officers", "rule": "L-1"});
    assert_eq!(out["joined"], join);
    assert_eq!(out["joins"], json!([join]));
}

/// A field the directory's `owners.code_fields` does not name (by the field
/// or its source column, without case nor separators) is refused, naming
/// it and the registered ones; none registered, every field is.
#[tokio::test]
async fn a_field_not_registered_as_an_owner_code_is_refused() {
    const OTHER: &str = "dataset: officers\nsource: officers\nkey: [Code]\n\
        owners: { code_fields: [CodAsesor, Agent] }\nfields:\n  \
        Code: { column: code, type: text }\n";
    const NONE: &str = "dataset: officers\nsource: officers\nkey: [Code]\nowners: {}\n\
        fields:\n  Code: { column: code, type: text }\n";
    const BY_COLUMN: &str = "dataset: officers\nsource: officers\nkey: [Code]\n\
        owners: { code_fields: [OFFICER] }\nfields:\n  Code: { column: code, type: text }\n";
    let log = Arc::new(Log::default());
    let ask = Some(json!({"directory": "officers", "field": "Officer"}));
    let other = Memory::with_directory(None, true, OTHER);
    let (status, out) = call(&other, &log, true, "PUT", ask.clone()).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{out}");
    assert_eq!(out["error"], "owners_field_not_registered");
    assert_eq!(out["field"], "Officer");
    assert_eq!(out["registered"], json!(["CodAsesor", "Agent"]));
    let (_, read) = call(&other, &log, false, "GET", None).await;
    assert_eq!(read["fields"], json!([]));
    let none = Memory::with_directory(None, true, NONE);
    let (status, out) = call(&none, &log, true, "PUT", ask.clone()).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(out["error"], "owners_field_not_registered");
    assert_eq!(out["registered"], json!([]));
    assert!(other.saved.lock().unwrap().is_empty());
    assert!(none.saved.lock().unwrap().is_empty());
    // Registered by its source column (`officer`), whatever the case.
    let by_column = Memory::with_directory(None, true, BY_COLUMN);
    let (status, out) = call(&by_column, &log, true, "PUT", ask).await;
    assert_eq!(status, StatusCode::CREATED, "{out}");
    // Taking the link out is never refused for it.
    let linked = Memory::with_directory(Some(GLOBALS), true, NONE);
    let (status, _) = call(&linked, &log, true, "PUT", Some(Value::Null)).await;
    assert_eq!(status, StatusCode::CREATED);
}

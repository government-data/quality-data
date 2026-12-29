//! The agent's decisions on a release over an ephemeral PostgreSQL and a
//! catalog in memory: approved, a conflict chosen, discarded, with the
//! people's refusals; another machine and anything else refused. Synthetic
//! names only.

use std::sync::Mutex;

use axum::body::Body;
use axum::routing::put;
use contracts::ModuleRegistry;
use quality::catalog::DatasetMapping;
use quality::config_release::flow::Landing;
use quality::config_release::{Conflict, DatasetIn, RulesIn, Submission};
use quality::module::QualityModule;
use quality_store::module_migrations::PgModuleMigrator;
use tower::ServiceExt;

use super::*;
use crate::configuration_api::require_updater;

const AGENT: &str =
    "Subject%3D%22O%3Dqd%2COU%3Dupdater%2CCN%3Dqd-master%22%3BSerialNumber%3D%221%22";
const LAKE: &str = "Subject%3D%22O%3Dqd%2COU%3Dlake%2CCN%3Dlake-1%22%3BSerialNumber%3D%222%22";

const LOANS: &str =
    "dataset: loans\nsource: loans\nfrom: { source: core_db, table: dbo.loans }\nkey: [Id]\nfields:\n  Id: { column: id, type: text }\n";
const RULES: &str = "dataset: loans\nrules:\n  - id: L-01\n    field: Id\n    check: required\n    severity: major\n    cause: capture\n    alert: Empty\n";

/// `main` with one dataset (so a release is a draft), the conflicts a draft gets, the steps taken.
#[derive(Default)]
struct Memory {
    conflicts: Mutex<Vec<Conflict>>,
    steps: Mutex<Vec<String>>,
    /// `main` moved meanwhile: an approval lands on conflicts.
    stale: Mutex<bool>,
}

impl Memory {
    fn step(&self, s: String) {
        self.steps.lock().unwrap().push(s);
    }
}

#[async_trait::async_trait]
impl ReleaseCatalog for Memory {
    async fn mappings(&self) -> Result<Vec<DatasetMapping>, String> {
        Ok(vec![DatasetMapping {
            dataset: "loans".into(),
            yaml: LOANS.into(),
        }])
    }
    async fn files_at(
        &self,
        _: &str,
        _: &str,
    ) -> Result<Option<(String, Vec<(String, String)>)>, String> {
        Ok(Some((
            LOANS.to_string(),
            vec![("Id.yaml".into(), RULES.into())],
        )))
    }
    async fn write_upstream(&self, s: &Submission, _: &str, _: &str) -> Result<String, String> {
        Ok(format!("up-{}", s.version))
    }
    async fn upstream_to_main(&self, v: &str, _: &str, _: &str) -> Result<Landing, String> {
        Ok(Landing::Main(format!("main-{v}")))
    }
    async fn release_draft(
        &self,
        v: &str,
        _: &str,
        _: &str,
    ) -> Result<(String, Vec<Conflict>), String> {
        Ok((format!("draft-{v}"), self.conflicts.lock().unwrap().clone()))
    }
    async fn resolve(
        &self,
        v: &str,
        d: &str,
        f: &str,
        body: Option<&str>,
        author: &str,
    ) -> Result<Option<String>, String> {
        self.step(format!(
            "resolve {v} {d}/{f} {} by {author}",
            body.is_some()
        ));
        Ok(Some("c".into()))
    }
    async fn approve(&self, v: &str, author: &str, _: &str) -> Result<Landing, String> {
        if *self.stale.lock().unwrap() {
            return Ok(Landing::Conflicts(vec!["loans/Id.yaml".into()]));
        }
        self.step(format!("approve {v} by {author}"));
        Ok(Landing::Main(format!("approved-{v}")))
    }
    async fn discard(&self, v: &str) -> Result<bool, String> {
        self.step(format!("discard {v}"));
        Ok(true)
    }
    async fn restore(&self, _: &str, _: &str, _: &str) -> Result<Option<String>, String> {
        Ok(None)
    }
}

#[derive(Default)]
struct Log(Mutex<Vec<Value>>);

#[async_trait::async_trait]
impl Audit for Log {
    async fn record(&self, body: Value) -> Result<(), String> {
        self.0.lock().unwrap().push(body);
        Ok(())
    }
}

fn submission(version: &str, sha: char) -> Submission {
    Submission {
        version: version.into(),
        source_tag: format!("v{version}"),
        source_commit: "ab".repeat(20),
        repository: "example-org/example-config".into(),
        sha256: sha.to_string().repeat(64),
        operator: "operator".into(),
        dry_run: false,
        sources: Vec::new(),
        extras: Default::default(),
        documents: Vec::new(),
        layouts: Vec::new(),
        datasets: vec![DatasetIn {
            dataset: "loans".into(),
            mapping: LOANS.into(),
            rules: vec![RulesIn {
                file: "Id.yaml".into(),
                yaml: RULES.into(),
            }],
        }],
        staged: false,
        seed: Vec::new(),
        dashboards: 0,
    }
}

struct Fixture {
    _db: testkit::TestDb,
    store: ReleaseStore,
    catalog: Arc<Memory>,
    log: Arc<Log>,
    app: Router,
}

/// The routes on an ephemeral PostgreSQL, behind the updater check, beside
/// a route of the same path (as `configuration_api`'s `PUT`).
async fn fixture() -> Fixture {
    let db = testkit::spawn_test_db().await;
    sqlx::query("CREATE ROLE qd_queue LOGIN PASSWORD 'queue'")
        .execute(&db.pool)
        .await
        .unwrap();
    let mut migrator = PgModuleMigrator::load(&db.pool).await.unwrap();
    ModuleRegistry::new()
        .register(QualityModule::default())
        .run_migrations(&mut migrator)
        .unwrap();
    migrator.run(&db.pool).await.unwrap();
    let store = ReleaseStore::new(db.pool.clone());
    let catalog = Arc::new(Memory::default());
    let log = Arc::new(Log::default());
    let app = Router::new()
        .route(
            "/updater/v1/configuration/{version}",
            put(|| async { StatusCode::ACCEPTED }),
        )
        .merge(routes(catalog.clone(), store.clone(), log.clone()))
        .layer(axum::middleware::from_fn(require_updater));
    Fixture {
        _db: db,
        store,
        catalog,
        log,
        app,
    }
}

impl Fixture {
    /// A pending draft `version`, with `conflicts`.
    async fn draft(&self, version: &str, sha: char, conflicts: &[(&str, &str)]) {
        *self.catalog.conflicts.lock().unwrap() = conflicts
            .iter()
            .map(|(d, f)| Conflict {
                dataset: d.to_string(),
                file: f.to_string(),
                exported: false,
            })
            .collect();
        let a = flow::receive(
            self.catalog.as_ref(),
            &self.store,
            version,
            &submission(version, sha),
        )
        .await
        .unwrap();
        assert_eq!(a["state"], "pending_approval", "{a}");
    }

    async fn call(
        &self,
        cert: Option<&str>,
        method: &str,
        uri: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut req = axum::http::Request::builder().method(method).uri(uri);
        if let Some(c) = cert {
            req = req.header("x-forwarded-tls-client-cert-info", c);
        }
        let body = body.map_or_else(Body::empty, |b| Body::from(b.to_string()));
        let res = self
            .app
            .clone()
            .oneshot(req.body(body).unwrap())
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
}

const BASE: &str = "/updater/v1/configuration";

#[tokio::test]
async fn the_agent_approves_a_draft_once_its_conflicts_are_chosen() {
    let f = fixture().await;
    f.draft("0.2.0", 'a', &[("loans", "Id.yaml")]).await;
    let op = json!({ "operator": "alice" });

    // Another machine, or none: refused before anything.
    for cert in [None, Some(LAKE)] {
        let (status, _) = f
            .call(cert, "POST", &format!("{BASE}/0.2.0/approve"), None)
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    // A conflict open: the people's refusal.
    let (status, body) = f
        .call(
            Some(AGENT),
            "POST",
            &format!("{BASE}/0.2.0/approve"),
            Some(op.clone()),
        )
        .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::CONFLICT, Some("conflicts_open"))
    );

    // A choice other than release/local is refused; a file not in
    // conflict too.
    let conflict = format!("{BASE}/0.2.0/conflicts/loans/Id.yaml");
    let (status, _) = f
        .call(
            Some(AGENT),
            "PUT",
            &conflict,
            Some(json!({ "choice": "edit", "yaml": "x" })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, body) = f
        .call(
            Some(AGENT),
            "PUT",
            &format!("{BASE}/0.2.0/conflicts/loans/mapping"),
            Some(json!({ "choice": "release" })),
        )
        .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::CONFLICT, Some("no_conflict"))
    );

    // Chosen: none left, then approved.
    let (status, body) = f
        .call(
            Some(AGENT),
            "PUT",
            &conflict,
            Some(json!({ "choice": "release", "operator": "alice" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["conflicts"], json!([]));
    let (status, body) = f
        .call(
            Some(AGENT),
            "POST",
            &format!("{BASE}/0.2.0/approve"),
            Some(op.clone()),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["commit"], "approved-0.2.0");
    let r = f.store.get("0.2.0").await.unwrap().unwrap();
    assert_eq!(r.state, "applied");
    assert_eq!(r.decided_by.as_deref(), Some("updater/qd-master (alice)"));
    let steps = f.catalog.steps.lock().unwrap().clone();
    assert!(steps
        .iter()
        .any(|s| s == "resolve 0.2.0 loans/Id.yaml true by updater/qd-master <updater/qd-master@accounts.invalid>"),
        "{steps:?}");
    assert!(steps
        .iter()
        .any(|s| s.starts_with("approve 0.2.0 by updater/qd-master")));

    // Again: no longer pending.
    let (status, body) = f
        .call(Some(AGENT), "POST", &format!("{BASE}/0.2.0/approve"), None)
        .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::CONFLICT, Some("not_pending"))
    );
    let (status, body) = f
        .call(Some(AGENT), "POST", &format!("{BASE}/9.9.9/approve"), None)
        .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::NOT_FOUND, Some("not_found"))
    );

    // Audited under the agent's machine, the operator named.
    let audited = f.log.0.lock().unwrap().clone();
    assert_eq!(audited.len(), 2, "{audited:?}");
    assert!(audited.iter().all(|a| a["service_account"] == "qd-master"
        && a["resource"] == "configuration/0.2.0"
        && a["user_agent"] == "qd config (operator alice)"));
    assert_eq!(audited[1]["event"], "approved");
    assert_eq!(audited[1]["action"], "quality:ApproveRules");
}

#[tokio::test]
async fn a_stale_draft_is_refused_and_a_draft_is_discarded() {
    let f = fixture().await;
    f.draft("0.2.0", 'a', &[]).await;
    *f.catalog.stale.lock().unwrap() = true;
    let (status, body) = f
        .call(Some(AGENT), "POST", &format!("{BASE}/0.2.0/approve"), None)
        .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::CONFLICT, Some("stale"))
    );
    assert_eq!(
        f.store.get("0.2.0").await.unwrap().unwrap().state,
        "pending_approval"
    );

    // Not JSON: refused; no body: no operator.
    let (status, _) = f
        .call(Some(AGENT), "DELETE", &format!("{BASE}/0.2.0"), None)
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let r = f.store.get("0.2.0").await.unwrap().unwrap();
    assert_eq!(
        (r.state.as_str(), r.decided_by.as_deref()),
        ("discarded", Some("updater/qd-master"))
    );
    let (status, body) = f
        .call(Some(AGENT), "DELETE", &format!("{BASE}/0.2.0"), None)
        .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::CONFLICT, Some("not_pending"))
    );
    let audited = f.log.0.lock().unwrap().clone();
    assert_eq!(audited.len(), 1);
    assert_eq!(
        (
            audited[0]["event"].as_str(),
            audited[0]["user_agent"].as_str()
        ),
        (Some("deleted"), Some("qd config"))
    );

    // The PUT beside them is still the other route's.
    let (status, _) = f
        .call(
            Some(AGENT),
            "PUT",
            &format!("{BASE}/0.3.0"),
            Some(json!({})),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED);
}

#[test]
fn only_a_plain_operator_is_written() {
    assert_eq!(
        operator(&json!({ "operator": "alice.b-c_d@x" })).as_deref(),
        Some("alice.b-c_d@x")
    );
    for bad in [
        json!({ "operator": "a b" }),
        json!({ "operator": "" }),
        json!({ "operator": "x".repeat(65) }),
        json!({ "operator": "<a>" }),
        json!({}),
    ] {
        assert_eq!(operator(&bad), None, "{bad}");
    }
}

#[test]
fn a_body_is_json_or_nothing() {
    assert_eq!(parsed(&Bytes::from_static(b"")), Some(json!({})));
    assert_eq!(parsed(&Bytes::from_static(b" \n")), Some(json!({})));
    assert_eq!(parsed(&Bytes::from_static(b"nope")), None);
}

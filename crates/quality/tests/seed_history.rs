//! A source's seed history (decision 0110) on an ephemeral PostgreSQL,
//! driven without a socket with the `Caller` the server would put in each
//! request: steps recorded applied and undone in order, audited on the
//! source's seed, read back by whoever views the source, refused out of
//! order or to whoever may not manage it. Synthetic values only.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::{Extension, Router};
use contracts::{Access, AuditEntry, AuditTrail, Caller, Change, Module, ModuleRegistry};
use quality::module::QualityModule;
use quality::source_store::Sealer;
use quality_store::module_migrations::PgModuleMigrator;
use serde_json::{json, Value};
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;

struct Plain;
impl Sealer for Plain {
    fn seal(&self, plain: &str) -> Result<String, String> {
        Ok(format!("sealed:{plain}"))
    }
    fn open(&self, sealed: &str) -> Result<String, String> {
        Ok(sealed.strip_prefix("sealed:").ok_or("not sealed")?.into())
    }
}

/// The actions a caller holds, on every source.
struct Holds(BTreeSet<&'static str>);
impl Access for Holds {
    fn can(&self, action: &str, resource: &str) -> bool {
        resource.starts_with("source/") && self.0.contains(action)
    }
    fn can_some(&self, action: &str) -> bool {
        self.0.contains(action)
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

struct Fixture {
    _db: testkit::TestDb,
    router: Router,
    log: Arc<Log>,
}

const MANAGER: &[&str] = &["quality:ViewSources", "quality:ManageSources"];
const VIEWER: &[&str] = &["quality:ViewSources"];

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
    let options = testkit::app_role(&db).await;
    for sql in [
        "GRANT USAGE ON SCHEMA quality TO app",
        "ALTER TABLE quality.sources OWNER TO app",
        "ALTER TABLE quality.source_engines OWNER TO app",
        "ALTER TABLE quality.source_deletions OWNER TO app",
        "ALTER TABLE quality.source_seed_events OWNER TO app",
    ] {
        sqlx::query(sql).execute(&db.pool).await.unwrap();
    }
    // A saved source, as its form would leave it (decision 0036).
    sqlx::query(
        "INSERT INTO quality.sources (name, driver, fields, secrets) \
         VALUES ('seeded', 'sqlserver', '{\"host\": \"db.example\"}', 'sealed:{}')",
    )
    .execute(&db.pool)
    .await
    .unwrap();
    let app = PgPoolOptions::new()
        .max_connections(4)
        .connect_with(options)
        .await
        .unwrap();
    let router = QualityModule::default()
        .with_sources(app, Arc::new(Plain), None)
        .user_router();
    Fixture {
        _db: db,
        router,
        log: Arc::new(Log::default()),
    }
}

impl Fixture {
    async fn call(
        &self,
        holds: &[&'static str],
        method: &str,
        uri: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let caller = Caller::new(
            "00000000-0000-0000-0000-0000000000a1".into(),
            None,
            "192.0.2.1".into(),
            None,
            Arc::new(Holds(holds.iter().copied().collect())),
            self.log.clone(),
        );
        let mut req = Request::builder().method(method).uri(uri);
        if body.is_some() {
            req = req.header("content-type", "application/json");
        }
        let body = body.map_or_else(Body::empty, |b| Body::from(b.to_string()));
        let res = self
            .router
            .clone()
            .layer(Extension(caller))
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

    async fn record(&self, step: &str, event: &str) -> (StatusCode, Value) {
        let body = json!({
            "step": step,
            "hash": format!("sha256:{}", "ab".repeat(32)),
            "release": "v0.1.0",
            "event": event,
            "rows": { "DMTransaccional.dbo.Synthetic": 20 },
        });
        self.call(MANAGER, "POST", "/quality/sources/seeded/seed", Some(body))
            .await
    }
}

const URI: &str = "/quality/sources/seeded/seed";

#[tokio::test]
async fn steps_are_recorded_in_order_audited_and_read_back() {
    let f = fixture().await;
    let (status, empty) = f.call(VIEWER, "GET", URI, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(empty["steps"], json!([]));

    assert_eq!(f.record("0001-base", "applied").await.0, StatusCode::OK);
    let (status, seen) = f.record("0002-day-b", "applied").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(seen["steps"].as_array().unwrap().len(), 2);
    assert_eq!(seen["steps"][1]["step"], "0002-day-b");
    assert_eq!(seen["steps"][1]["state"], "applied");
    assert_eq!(
        seen["steps"][1]["rows"]["DMTransaccional.dbo.Synthetic"],
        20
    );
    assert_eq!(
        seen["steps"][1]["recorded_by"],
        "00000000-0000-0000-0000-0000000000a1"
    );

    // Undone from the newest down; the base again after its undo.
    assert_eq!(
        f.record("0001-base", "undone").await,
        (StatusCode::CONFLICT, json!({"error": "out_of_order"}))
    );
    assert_eq!(
        f.record("0002-day-b", "applied").await.1,
        json!({"error": "already_applied"})
    );
    assert_eq!(f.record("0002-day-b", "undone").await.0, StatusCode::OK);
    assert_eq!(
        f.record("0002-day-b", "undone").await.1,
        json!({"error": "not_applied"})
    );
    assert_eq!(f.record("0001-base", "undone").await.0, StatusCode::OK);
    assert_eq!(f.record("0001-base", "applied").await.0, StatusCode::OK);

    let (status, seen) = f.call(VIEWER, "GET", URI, None).await;
    assert_eq!(status, StatusCode::OK);
    let states: Vec<(String, String)> = seen["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            (
                s["step"].as_str().unwrap().into(),
                s["state"].as_str().unwrap().into(),
            )
        })
        .collect();
    assert_eq!(
        states,
        [
            ("0001-base".into(), "applied".into()),
            ("0002-day-b".into(), "undone".into())
        ]
    );
    assert_eq!(seen["events"].as_array().unwrap().len(), 5);
    assert_eq!(seen["events"][0]["step"], "0001-base");
    assert_eq!(seen["events"][0]["event"], "applied");

    let audited: Vec<(String, Change)> = f
        .log
        .0
        .lock()
        .unwrap()
        .iter()
        .map(|e| (e.resource.clone(), e.change))
        .collect();
    assert_eq!(
        audited,
        [
            ("source/seeded/seed/0001-base".to_string(), Change::Created),
            ("source/seeded/seed/0002-day-b".to_string(), Change::Created),
            ("source/seeded/seed/0002-day-b".to_string(), Change::Deleted),
            ("source/seeded/seed/0001-base".to_string(), Change::Deleted),
            ("source/seeded/seed/0001-base".to_string(), Change::Created),
        ]
    );
}

#[tokio::test]
async fn only_who_manages_the_source_records_and_only_a_saved_source() {
    let f = fixture().await;
    let body = json!({
        "step": "0001-base",
        "hash": format!("sha256:{}", "ab".repeat(32)),
        "release": "v0.1.0",
        "event": "applied",
    });
    assert_eq!(
        f.call(VIEWER, "POST", URI, Some(body.clone())).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(f.call(&[], "GET", URI, None).await.0, StatusCode::FORBIDDEN);
    let other = "/quality/sources/missing/seed";
    assert_eq!(
        f.call(MANAGER, "POST", other, Some(body.clone())).await,
        (StatusCode::NOT_FOUND, json!({"error": "not_found"}))
    );
    assert_eq!(
        f.call(VIEWER, "GET", other, None).await.0,
        StatusCode::NOT_FOUND
    );
    let mut bad = body;
    bad["hash"] = json!("md5:abc");
    assert_eq!(
        f.call(MANAGER, "POST", URI, Some(bad)).await,
        (StatusCode::UNPROCESSABLE_ENTITY, json!({"error": "hash"}))
    );
    assert!(f.log.0.lock().unwrap().is_empty(), "nothing audited");
}

//! One server, one source (decision 0108: a source is a server): a SQL
//! source is refused, 409 `source_host_taken` naming the other source,
//! when another already names its server (same driver, host once
//! normalized, port or the driver's); another port is another server; a
//! pair that shared a server before the rule keeps saving while its
//! server stays. Through the people's routes on an ephemeral PostgreSQL.
//! Synthetic values only.

use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::{Extension, Router};
use contracts::{Access, AuditEntry, AuditTrail, Caller, Module, ModuleRegistry};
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

/// Manages every source.
struct Admin;
impl Access for Admin {
    fn can(&self, action: &str, _: &str) -> bool {
        action.starts_with("quality:")
    }
    fn can_some(&self, action: &str) -> bool {
        action.starts_with("quality:")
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
    db: testkit::TestDb,
    router: Router,
    log: Arc<Log>,
}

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
        "ALTER TABLE quality.source_tables OWNER TO app",
        "ALTER TABLE quality.source_catalogs OWNER TO app",
        "ALTER TABLE quality.catalog_tables OWNER TO app",
        "ALTER TABLE quality.source_databases OWNER TO app",
        "ALTER TABLE quality.jobs OWNER TO app",
        "ALTER TABLE quality.cuts OWNER TO app",
        "ALTER TABLE quality.cut_waits OWNER TO app",
        "ALTER TABLE quality.chain_starts OWNER TO app",
        "ALTER TABLE quality.cut_origins OWNER TO app",
        "ALTER TABLE quality.map_samples OWNER TO app",
        "ALTER TABLE quality.map_discards OWNER TO app",
        "ALTER TABLE quality.load_observations OWNER TO app",
        "ALTER TABLE quality.load_baselines OWNER TO app",
        "ALTER TABLE quality.load_measure_baselines OWNER TO app",
        "ALTER TABLE quality.load_anomalies OWNER TO app",
        "ALTER TABLE quality.retired_layers_buckets OWNER TO app",
        "ALTER TABLE quality.reference_refusals OWNER TO app",
        "GRANT SELECT ON quality.run_summary TO app",
        "GRANT SELECT ON quality.job_bundles, quality.job_reports TO app",
    ] {
        sqlx::query(sql).execute(&db.pool).await.unwrap();
    }
    let app = PgPoolOptions::new()
        .max_connections(8)
        .connect_with(options)
        .await
        .unwrap();
    let router = QualityModule::default()
        .with_sources(app, Arc::new(Plain), None)
        .user_router();
    Fixture {
        db,
        router,
        log: Arc::new(Log::default()),
    }
}

impl Fixture {
    async fn put(&self, name: &str, body: Value) -> (StatusCode, Value) {
        let caller = Caller::new(
            "00000000-0000-0000-0000-0000000000a1".into(),
            None,
            "192.0.2.1".into(),
            None,
            Arc::new(Admin),
            self.log.clone(),
        );
        let req = Request::builder()
            .method("PUT")
            .uri(format!("/quality/sources/{name}"))
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let res = self
            .router
            .clone()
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

    fn audited(&self) -> usize {
        self.log.0.lock().unwrap().len()
    }
}

fn sqlserver(host: &str, port: Option<&str>, database: &str) -> Value {
    let mut fields = json!({ "host": host, "database": database });
    if let Some(p) = port {
        fields["port"] = json!(p);
    }
    json!({
        "driver": "sqlserver",
        "fields": fields,
        "secrets": { "user": "reader", "password": "synthetic" },
    })
}

#[tokio::test]
async fn a_second_source_on_a_linked_server_is_refused_naming_the_first() {
    let f = fixture().await;
    assert_eq!(
        f.put("sqlserver", sqlserver("10.0.0.9", None, "DMTransaccional"))
            .await
            .0,
        StatusCode::CREATED
    );
    let audited = f.audited();
    // The same server written otherwise: case, trailing dot, the port
    // the driver takes by default.
    for (host, port) in [("10.0.0.9", Some("1433")), (" 10.0.0.9. ", None)] {
        let (status, body) = f
            .put("agencias", sqlserver(host, port, "DMBdAgencias"))
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{host:?} {port:?}");
        assert_eq!(
            body,
            json!({ "error": "source_host_taken", "source": "sqlserver", "server": "10.0.0.9:1433" })
        );
    }
    assert_eq!(f.audited(), audited, "a refusal is not audited");
    // Another port is another instance; another driver another server.
    assert_eq!(
        f.put(
            "agencias",
            sqlserver("10.0.0.9", Some("1434"), "DMBdAgencias")
        )
        .await
        .0,
        StatusCode::CREATED
    );
    // Moving it onto the first's server is refused too; staying saves.
    let (status, body) = f
        .put("agencias", sqlserver("10.0.0.9", Some("1433"), "B"))
        .await;
    assert_eq!(
        (status, body["source"].clone()),
        (StatusCode::CONFLICT, json!("sqlserver"))
    );
    assert_eq!(
        f.put("agencias", sqlserver("10.0.0.9", Some("1434"), "C"))
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    // The first edits its own server freely.
    assert_eq!(
        f.put("sqlserver", sqlserver("10.0.0.9", Some("1433"), "D"))
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    let pg = json!({ "driver": "postgres",
        "fields": { "host": "10.0.0.9", "port": "1433", "database": "x" },
        "secrets": { "user": "r", "password": "synthetic" } });
    assert_eq!(f.put("pg", pg).await.0, StatusCode::CREATED);
    let v6 = |h: &str| {
        json!({ "driver": "mysql", "fields": { "host": h, "database": "x" },
        "secrets": { "user": "r", "password": "synthetic" } })
    };
    assert_eq!(f.put("my", v6("[::1]")).await.0, StatusCode::CREATED);
    assert_eq!(f.put("my2", v6("0:0::1")).await.0, StatusCode::CONFLICT);
}

#[tokio::test]
async fn sources_that_shared_a_server_before_the_rule_keep_saving() {
    let f = fixture().await;
    for name in ["sqlserver", "agencias"] {
        sqlx::query(
            "INSERT INTO quality.sources (name, driver, fields, secrets) \
             VALUES ($1, 'sqlserver', '{\"host\": \"10.0.0.9\", \"database\": \"A\"}', \
             'sealed:{\"user\":\"r\",\"password\":\"synthetic\"}')",
        )
        .bind(name)
        .execute(&f.db.pool)
        .await
        .unwrap();
    }
    // Its server unchanged (written another way): saved.
    assert_eq!(
        f.put("agencias", sqlserver("10.0.0.9.", Some("1433"), "B"))
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    // Off it, then back: refused.
    assert_eq!(
        f.put("agencias", sqlserver("10.0.0.9", Some("1434"), "B"))
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        f.put("agencias", sqlserver("10.0.0.9", None, "B")).await.0,
        StatusCode::CONFLICT
    );
}

#[tokio::test]
async fn two_sources_saved_at_once_on_one_server_one_is_refused() {
    let f = fixture().await;
    let (a, b) = tokio::join!(
        f.put("uno", sqlserver("10.0.0.7", None, "A")),
        f.put("dos", sqlserver("10.0.0.7", None, "B")),
    );
    let mut statuses = [a.0, b.0];
    statuses.sort();
    assert_eq!(statuses, [StatusCode::CREATED, StatusCode::CONFLICT]);
}

//! Two sources on one engine (follow-up of "one server, one source",
//! 2026-12-28): each source's own listing also says which engine its
//! catalog reaches; two sources of one driver with the same answer are
//! listed with each other in `same_engine_as` (only the ones the caller may
//! view), told once per pair in the bell, and forgotten once a source's
//! fields change. A warning, never a refusal. Through the run report and
//! the people's routes on an ephemeral PostgreSQL. Synthetic values only.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::{Extension, Router};
use contracts::{Access, AuditEntry, AuditTrail, Caller, Module, ModuleRegistry};
use quality::bundle::{self, Bundle, BundleSigner, BundleStatement, Expect, RunAs};
use quality::machine_tokens::{MachineCaller, MachineTokens};
use quality::module::QualityModule;
use quality::run_report_api::RunReportServices;
use quality::source_store::Sealer;
use quality_store::module_migrations::PgModuleMigrator;
use serde_json::{json, Value};
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;

struct Tokens;
impl MachineTokens for Tokens {
    fn client(&self, token: &str) -> Option<MachineCaller> {
        Some(MachineCaller {
            client: token.strip_prefix("token-")?.to_string(),
            machine: None,
        })
    }
}

struct Signed;
impl BundleSigner for Signed {
    fn sign(&self, typ: &str, claims: &str) -> String {
        format!("{typ}|{claims}")
    }
    fn verify(&self, typ: &str, token: &str) -> Option<String> {
        token.strip_prefix(&format!("{typ}|")).map(str::to_string)
    }
}

struct Sealed;
impl Sealer for Sealed {
    fn seal(&self, plain: &str) -> Result<String, String> {
        Ok(format!("sealed:{plain}"))
    }
    fn open(&self, sealed: &str) -> Result<String, String> {
        Ok(sealed.strip_prefix("sealed:").ok_or("not sealed")?.into())
    }
}

/// May do everything on the sources it names (`None`: every source).
struct Sees(Option<&'static str>);
impl Access for Sees {
    fn can(&self, action: &str, resource: &str) -> bool {
        action.starts_with("quality:")
            && self
                .0
                .is_none_or(|only| resource == format!("source/{only}"))
    }
    fn can_some(&self, action: &str) -> bool {
        action.starts_with("quality:")
    }
}

struct NoLog;
#[async_trait::async_trait]
impl AuditTrail for NoLog {
    async fn record(&self, _: &Caller, _: &AuditEntry) -> Result<(), String> {
        Ok(())
    }
}

struct Fixture {
    _db: testkit::TestDb,
    app: sqlx::PgPool,
    reports: Router,
    sources: Router,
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
    let mut grants = vec!["GRANT USAGE ON SCHEMA quality TO app".to_string()];
    for table in [
        "job_bundles",
        "job_reports",
        "jobs",
        "cuts",
        "sources",
        "source_deletions",
        "source_tables",
        "source_catalogs",
        "catalog_tables",
        "source_databases",
        "source_engines",
    ] {
        grants.push(format!("ALTER TABLE quality.{table} OWNER TO app"));
    }
    for sql in grants {
        sqlx::query(&sql).execute(&db.pool).await.unwrap();
    }
    let app = PgPoolOptions::new()
        .max_connections(8)
        .connect_with(options)
        .await
        .unwrap();
    let reports = QualityModule::default()
        .with_run_reports(
            app.clone(),
            RunReportServices {
                tokens: Arc::new(Tokens),
                signer: Arc::new(Signed),
                catalog: None,
                sealer: None,
                log: None,
                links: None,
                watch: None,
            },
        )
        .router();
    let sources = QualityModule::default()
        .with_sources(app.clone(), Arc::new(Sealed), None)
        .user_router();
    Fixture {
        _db: db,
        app,
        reports,
        sources,
    }
}

fn caller(only: Option<&'static str>) -> Caller {
    Caller::new(
        "00000000-0000-0000-0000-0000000000a1".into(),
        None,
        "192.0.2.1".into(),
        None,
        Arc::new(Sees(only)),
        Arc::new(NoLog),
    )
}

fn read(id: &str, columns: &[&str]) -> BundleStatement {
    BundleStatement {
        id: id.into(),
        sql: "SELECT 1".into(),
        expects: Expect::Rows {
            columns: columns
                .iter()
                .map(|n| ((*n).into(), "varchar".into()))
                .collect(),
            max_rows: 100,
        },
        run_as: RunAs::Job,
        reads_source: true,
        only_if_rows: None,
        lock: None,
        needs: None,
    }
}

impl Fixture {
    async fn put(&self, name: &str, port: &str) -> StatusCode {
        let body = json!({
            "driver": "sqlserver",
            "fields": { "host": "10.0.0.9", "port": port, "database": "A" },
            "secrets": { "user": "reader", "password": "synthetic" },
        });
        let req = Request::put(format!("/quality/sources/{name}"))
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let res = self
            .sources
            .clone()
            .layer(Extension(caller(None)))
            .oneshot(req)
            .await
            .unwrap();
        res.status()
    }

    async fn list(&self, only: Option<&'static str>) -> Vec<Value> {
        let req = Request::get("/quality/sources")
            .body(Body::empty())
            .unwrap();
        let res = self
            .sources
            .clone()
            .layer(Extension(caller(only)))
            .oneshot(req)
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    /// A done listing of `source`'s own catalog whose engine said `engine`.
    async fn listed(&self, run: &str, source: &str, engine: Value) {
        let report = json!({ "state": "done", "statements": [
            { "id": "listing", "state": "done", "rows": [["dbo", "T", "c", "varchar", "NO"]] },
            { "id": "engine", "state": "done", "rows": [engine] },
        ]});
        assert_eq!(
            self.report(run, source, report).await,
            StatusCode::NO_CONTENT
        );
    }

    /// `report` (its digest added) of a listing of `source`'s own catalog
    /// with its `engine` statement.
    async fn report(&self, run: &str, source: &str, mut report: Value) -> StatusCode {
        let b = Bundle {
            job_id: run.into(),
            kind: "tables".into(),
            dataset: None,
            cut: None,
            attempt: 1,
            run_id: None,
            run_seq: None,
            catalog_commit: None,
            compiler_version: "test".into(),
            placeholders: vec![],
            statements: vec![
                read(
                    "listing",
                    &[
                        "table_schema",
                        "table_name",
                        "column_name",
                        "data_type",
                        "is_nullable",
                    ],
                ),
                read(quality::source_engine::STATEMENT, &["engine_id", "label"]),
            ],
        };
        sqlx::query(
            "INSERT INTO quality.job_bundles (run, kind, digest, bundle, asked_by, source)
             VALUES ($1, 'tables', $2, $3, 'runner', $4)",
        )
        .bind(run)
        .bind(b.digest())
        .bind(bundle::sign(&Signed, &b))
        .bind(source)
        .execute(&self.app)
        .await
        .unwrap();
        report["digest"] = json!(b.digest());
        let req = Request::post(format!("/internal/quality/v1/runs/{run}/report"))
            .header("content-type", "application/json")
            .header("authorization", "Bearer token-runner")
            .body(Body::from(report.to_string()))
            .unwrap();
        let res = self.reports.clone().oneshot(req).await.unwrap();
        res.status()
    }

    async fn asks(&self, source: &str) -> bool {
        quality::source_engine_store::asks(&self.app, source)
            .await
            .unwrap()
    }

    /// The listings of `source` queued (a save queues one).
    async fn queued(&self, source: &str) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM quality.jobs
              WHERE kind = 'tables' AND parameters->>'source' = $1 AND state = 'queued'",
        )
        .bind(source)
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    async fn kept_listing(&self, source: &str) -> Option<String> {
        sqlx::query_scalar("SELECT job::text FROM quality.source_tables WHERE source = $1")
            .bind(source)
            .fetch_optional(&self.app)
            .await
            .unwrap()
    }
}

fn of<'a>(list: &'a [Value], name: &str) -> &'a Value {
    list.iter().find(|s| s["name"] == name).unwrap()
}

#[tokio::test]
async fn two_sources_on_one_engine_are_warned_about_not_refused() {
    let f = fixture().await;
    // Another port of one host: allowed (decision 0108's rule) ...
    assert_eq!(f.put("sqlserver", "1433").await, StatusCode::CREATED);
    assert_eq!(f.put("agencias", "1435").await, StatusCode::CREATED);
    assert_eq!(f.put("otro", "1436").await, StatusCode::CREATED);
    // ... but the same engine behind both (a forward), compared trimmed
    // and in lower case; a third on another engine.
    f.listed(
        "0b9c6a1e-0000-4000-8000-000000000051",
        "sqlserver",
        json!(["SRV01|srv01|", "SRV01"]),
    )
    .await;
    f.listed(
        "0b9c6a1e-0000-4000-8000-000000000052",
        "agencias",
        json!([" srv01|SRV01| ", "SRV01"]),
    )
    .await;
    f.listed(
        "0b9c6a1e-0000-4000-8000-000000000053",
        "otro",
        json!(["SRV02||", "SRV02"]),
    )
    .await;
    let all = f.list(None).await;
    assert_eq!(of(&all, "agencias")["same_engine_as"], json!(["sqlserver"]));
    assert_eq!(of(&all, "sqlserver")["same_engine_as"], json!(["agencias"]));
    assert_eq!(of(&all, "agencias")["engine"], "SRV01");
    assert_eq!(of(&all, "otro")["same_engine_as"], json!([]));
    assert_eq!(of(&all, "otro")["engine"], "SRV02");
    // Whoever sees only one of them is not told the other's name.
    let one = f.list(Some("agencias")).await;
    assert_eq!(one.len(), 1);
    assert_eq!(of(&one, "agencias")["same_engine_as"], json!([]));
    // One notification for the pair, for whoever may manage both.
    let pairs = quality::notices::engines::read(&f.app).await.unwrap();
    assert_eq!(pairs.len(), 1);
    let n = quality::notices::engines::same_engine(&pairs[0]);
    assert_eq!(n.key, "quality:same-engine:agencias:sqlserver");
    assert_eq!(n.body["audience"]["all"][0]["resource"], "source/agencias");
    assert_eq!(n.body["audience"]["all"][1]["resource"], "source/sqlserver");
    // Its server changed: what its engine said is forgotten until the next
    // listing asks again.
    assert_eq!(f.put("agencias", "1437").await, StatusCode::NO_CONTENT);
    let after = f.list(None).await;
    assert_eq!(of(&after, "sqlserver")["same_engine_as"], json!([]));
    assert!(of(&after, "agencias").get("engine").is_none());
    assert!(quality::notices::engines::read(&f.app)
        .await
        .unwrap()
        .is_empty());
    // An engine that would not say forgets the earlier answer.
    f.listed(
        "0b9c6a1e-0000-4000-8000-000000000054",
        "otro",
        json!(["||", ""]),
    )
    .await;
    assert!(of(&f.list(None).await, "otro").get("engine").is_none());
}

/// Which engine is asked best effort: a listing whose `engine` statement
/// alone failed is kept, the identity left unknown and no longer asked
/// until the source is saved again; a save queues the listing that asks.
#[tokio::test]
async fn an_engine_that_cannot_be_asked_leaves_the_listing_whole() {
    let f = fixture().await;
    assert_eq!(f.put("pg_like", "1433").await, StatusCode::CREATED);
    // Saving queued its listing, which asks the engine (item 4).
    assert_eq!(f.queued("pg_like").await, 1);
    assert!(f.asks("pg_like").await);
    let run = "0b9c6a1e-0000-4000-8000-000000000061";
    let failed = json!({ "state": "failed", "error_class": "permission_denied", "statements": [
        { "id": "listing", "state": "done", "rows": [["dbo", "T", "c", "varchar", "NO"]] },
        { "id": "engine", "state": "failed", "message": "permission denied" },
    ]});
    assert_eq!(
        f.report(run, "pg_like", failed).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(f.kept_listing("pg_like").await.as_deref(), Some(run));
    assert!(!f.asks("pg_like").await, "not asked again");
    let all = f.list(None).await;
    assert!(of(&all, "pg_like").get("engine").is_none());
    assert_eq!(of(&all, "pg_like")["same_engine_as"], json!([]));
    assert!(quality::notices::engines::read(&f.app)
        .await
        .unwrap()
        .is_empty());
    // Saved again (even unchanged): asked again by the listing it queues.
    assert_eq!(f.put("pg_like", "1433").await, StatusCode::NO_CONTENT);
    assert!(f.asks("pg_like").await);
    // A read identity stays across a save that changes nothing ...
    f.listed(
        "0b9c6a1e-0000-4000-8000-000000000062",
        "pg_like",
        json!(["SRV09||", "SRV09"]),
    )
    .await;
    assert_eq!(f.put("pg_like", "1433").await, StatusCode::NO_CONTENT);
    assert_eq!(of(&f.list(None).await, "pg_like")["engine"], "SRV09");
    // ... and is forgotten when its server changes (item 3).
    assert_eq!(f.put("pg_like", "1440").await, StatusCode::NO_CONTENT);
    assert!(of(&f.list(None).await, "pg_like").get("engine").is_none());
    // A listing that failed itself is not kept.
    let run = "0b9c6a1e-0000-4000-8000-000000000063";
    let failed = json!({ "state": "failed", "error_class": "statement_failed", "statements": [
        { "id": "listing", "state": "failed", "message": "no" },
    ]});
    assert_eq!(
        f.report(run, "pg_like", failed).await,
        StatusCode::NO_CONTENT
    );
    assert_ne!(f.kept_listing("pg_like").await.as_deref(), Some(run));
}

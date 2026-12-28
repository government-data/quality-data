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
        let report = json!({ "digest": b.digest(), "state": "done", "statements": [
            { "id": "listing", "state": "done", "rows": [["dbo", "T", "c", "varchar", "NO"]] },
            { "id": "engine", "state": "done", "rows": [engine] },
        ]});
        let req = Request::post(format!("/internal/quality/v1/runs/{run}/report"))
            .header("content-type", "application/json")
            .header("authorization", "Bearer token-runner")
            .body(Body::from(report.to_string()))
            .unwrap();
        let res = self.reports.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::NO_CONTENT, "{source}");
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
    // One notification for the pair, for whoever manages every source.
    let pairs = quality::notices::engines::read(&f.app).await.unwrap();
    assert_eq!(pairs.len(), 1);
    let n = quality::notices::engines::same_engine(&pairs[0]);
    assert_eq!(n.key, "quality:same-engine:agencias:sqlserver");
    assert_eq!(n.body["audience"]["resource"], "source/*");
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

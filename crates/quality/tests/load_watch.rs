//! The loads' watch (decision 0115) on an ephemeral PostgreSQL, driven
//! without a socket: extracts done report their rows; the first loads only
//! teach, a load far below the band is kept as out of range (not learned),
//! accepting it folds it into the baseline, three in a row far above are a
//! level shift; the source's page lists the series, and the settings saved
//! go to the source's document; a files set loaded only by new files takes
//! a cut with no new file (no row) as empty, not out of range. Synthetic
//! names only.

use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::{Extension, Router};
use contracts::{Access, AuditEntry, AuditTrail, Caller, Module, ModuleRegistry};
use quality::bundle::{self, Bundle, BundleSigner, BundleStatement, Expect, RunAs};
use quality::catalog::{Catalog, CatalogSnapshot, DatasetMapping};
use quality::load_watch::{SourceDocuments, Watch};
use quality::machine_tokens::{MachineCaller, MachineTokens};
use quality::module::QualityModule;
use quality::run_report_api::RunReportServices;
use quality::source_store::Sealer;
use quality_store::module_migrations::PgModuleMigrator;
use serde_json::{json, Value};
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;

const TABLE: &str = "Core.dbo.Loans";

struct Tokens;
impl MachineTokens for Tokens {
    fn client(&self, token: &str) -> Option<MachineCaller> {
        Some(MachineCaller {
            client: token.strip_prefix("token-")?.to_string(),
            machine: None,
        })
    }
}

struct Plain;
impl BundleSigner for Plain {
    fn sign(&self, typ: &str, claims: &str) -> String {
        format!("{typ}|{claims}")
    }
    fn verify(&self, typ: &str, token: &str) -> Option<String> {
        token.strip_prefix(&format!("{typ}|")).map(str::to_string)
    }
}

struct Clear;
impl Sealer for Clear {
    fn seal(&self, plain: &str) -> Result<String, String> {
        Ok(plain.into())
    }
    fn open(&self, sealed: &str) -> Result<String, String> {
        Ok(sealed.into())
    }
}

#[derive(Default)]
struct Docs(Mutex<Option<String>>);

#[async_trait::async_trait]
impl SourceDocuments for Docs {
    async fn read(&self, _: &str) -> Result<Option<String>, String> {
        Ok(self.0.lock().unwrap().clone())
    }
    async fn write(&self, _: &str, body: &str, _: &str) -> Result<String, String> {
        *self.0.lock().unwrap() = Some(body.into());
        Ok("c0ffee".into())
    }
}

struct Everything;
impl Access for Everything {
    fn can(&self, _: &str, _: &str) -> bool {
        true
    }
    fn can_some(&self, _: &str) -> bool {
        true
    }
}

#[derive(Default)]
struct Trail(Mutex<Vec<String>>);
#[async_trait::async_trait]
impl AuditTrail for Trail {
    async fn record(&self, _: &Caller, e: &AuditEntry) -> Result<(), String> {
        self.0.lock().unwrap().push(e.resource.clone());
        Ok(())
    }
}

/// The catalog: `movs`, a files set of `entregas` loaded incrementally
/// (only new files).
struct Movs;
#[async_trait::async_trait]
impl Catalog for Movs {
    async fn snapshot(&self, _: &str) -> Result<Option<CatalogSnapshot>, String> {
        Ok(None)
    }
    async fn mappings(&self) -> Result<Vec<DatasetMapping>, String> {
        Ok(vec![DatasetMapping {
            dataset: "movs".into(),
            yaml: "dataset: movs\nsource: movs\nfrom: { source: entregas, table: movs.movs, \
                   load: { strategy: incremental } }\nfields:\n  \
                   Valor: { column: valor, type: number }\n"
                .into(),
        }])
    }
}

fn run_id(i: usize) -> String {
    format!("0b9c6a1e-0000-4000-8000-{i:012}")
}

fn extract(run: &str, dataset: &str, rejects: bool) -> Bundle {
    let count = |id: &str| BundleStatement {
        id: id.into(),
        sql: "SELECT count(*) AS n FROM t".into(),
        expects: Expect::Rows {
            columns: vec![("n".into(), "bigint".into())],
            max_rows: 1,
        },
        run_as: RunAs::Job,
        reads_source: false,
        only_if_rows: None,
        lock: None,
        needs: None,
    };
    let mut statements = vec![count(quality::load_watch::LOADED)];
    if rejects {
        statements.push(count(quality::load_watch::REJECTED));
    }
    Bundle {
        job_id: run.into(),
        kind: "extract".into(),
        dataset: Some(dataset.into()),
        cut: Some("2026-12-21".into()),
        attempt: 1,
        run_id: Some(run.into()),
        run_seq: Some(1),
        catalog_commit: Some("c0ffee".into()),
        compiler_version: "test".into(),
        placeholders: vec![],
        statements,
    }
}

struct Fixture {
    _db: testkit::TestDb,
    app: sqlx::PgPool,
    workers: Router,
    people: Router,
    docs: Arc<Docs>,
    trail: Arc<Trail>,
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
    for t in [
        "job_bundles",
        "job_reports",
        "cuts",
        "cut_origins",
        "sources",
        "source_deletions",
        "load_observations",
        "load_baselines",
        "load_anomalies",
        "load_measure_baselines",
    ] {
        sqlx::query(&format!("ALTER TABLE quality.{t} OWNER TO app"))
            .execute(&db.pool)
            .await
            .unwrap();
    }
    sqlx::query("GRANT USAGE ON SCHEMA quality TO app")
        .execute(&db.pool)
        .await
        .unwrap();
    let app = PgPoolOptions::new()
        .max_connections(4)
        .connect_with(options)
        .await
        .unwrap();
    for sql in [
        "INSERT INTO quality.sources (name, driver, secrets) VALUES ('core', 'sqlserver', 'x')",
        "INSERT INTO quality.cut_origins (dataset, cut, source, table_name)
         VALUES ('loans', DATE '2026-12-21', 'core', 'Core.dbo.Loans')",
        "INSERT INTO quality.sources (name, driver, secrets) VALUES ('entregas', 'files', 'x')",
        "INSERT INTO quality.cut_origins (dataset, cut, source, table_name)
         VALUES ('movs', DATE '2026-12-21', 'entregas', 'movs.movs')",
    ] {
        sqlx::query(sql).execute(&app).await.unwrap();
    }
    let docs = Arc::new(Docs::default());
    let watch = Arc::new(Watch {
        documents: Some(docs.clone() as Arc<dyn SourceDocuments>),
        names: None,
        catalog: Some(Arc::new(Movs)),
    });
    let module = QualityModule::default()
        .with_sources(app.clone(), Arc::new(Clear), Some(Arc::new(Movs)))
        .with_load_watch(watch.clone())
        .with_run_reports(
            app.clone(),
            RunReportServices {
                tokens: Arc::new(Tokens),
                signer: Arc::new(Plain),
                catalog: None,
                sealer: None,
                log: None,
                links: None,
                watch: Some(watch),
            },
        );
    let trail = Arc::new(Trail::default());
    let caller = Caller::new(
        "00000000-0000-4000-8000-000000000001".into(),
        None,
        "127.0.0.1".into(),
        None,
        Arc::new(Everything),
        trail.clone(),
    );
    Fixture {
        _db: db,
        app,
        workers: module.router(),
        people: module.user_router().layer(Extension(caller)),
        docs,
        trail,
    }
}

impl Fixture {
    /// An extract run `i` done, reporting `rows`.
    async fn load(&self, i: usize, rows: i64) {
        self.load_of("loans", i, rows).await;
    }

    /// An extract run `i` of `dataset` done, reporting `rows`.
    async fn load_of(&self, dataset: &str, i: usize, rows: i64) {
        self.load_with(dataset, i, rows, None).await;
    }

    /// An extract run `i` of `dataset` done, reporting `rows` loaded and
    /// `rejected` sent to rejects (a files load).
    async fn load_with(&self, dataset: &str, i: usize, rows: i64, rejected: Option<i64>) {
        let run = run_id(i);
        let b = extract(&run, dataset, rejected.is_some());
        sqlx::query(
            "INSERT INTO quality.job_bundles (run, kind, dataset, cut, digest, bundle, asked_by)
             VALUES ($1, 'extract', $4, DATE '2026-12-21', $2, $3, 'runner')",
        )
        .bind(&run)
        .bind(b.digest())
        .bind(bundle::sign(&Plain, &b))
        .bind(dataset)
        .execute(&self.app)
        .await
        .unwrap();
        let mut statements =
            vec![json!({ "id": "loaded_rows", "state": "done", "rows": [[rows]] })];
        if let Some(r) = rejected {
            statements.push(json!({ "id": "rejected_rows", "state": "done", "rows": [[r]] }));
        }
        let report = json!({ "digest": b.digest(), "state": "done", "statements": statements });
        let req = Request::post(format!("/internal/quality/v1/runs/{run}/report"))
            .header("content-type", "application/json")
            .header("authorization", "Bearer token-runner")
            .body(Body::from(report.to_string()))
            .unwrap();
        let res = self.workers.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::NO_CONTENT);
    }

    async fn verdicts(&self) -> Vec<String> {
        sqlx::query_scalar("SELECT verdict FROM quality.load_observations ORDER BY id")
            .fetch_all(&self.app)
            .await
            .unwrap()
    }

    async fn call(&self, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        let req = Request::builder()
            .method(method)
            .uri(uri)
            .header("content-type", "application/json")
            .body(Body::from(body.map(|b| b.to_string()).unwrap_or_default()))
            .unwrap();
        let res = self.people.clone().oneshot(req).await.unwrap();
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

#[tokio::test]
async fn a_load_far_below_its_band_is_kept_apart_until_accepted() {
    let f = fixture().await;
    for (i, rows) in [1000, 1010, 990, 1005, 995].into_iter().enumerate() {
        f.load(i, rows).await;
    }
    assert_eq!(f.verdicts().await, vec!["learning"; 5]);
    f.load(5, 1002).await;
    f.load(6, 10).await;
    let v = f.verdicts().await;
    assert_eq!(&v[5..], ["normal", "anomaly"]);
    let (low, high, direction): (f64, f64, String) = sqlx::query_as(
        "SELECT expected_low, expected_high, direction FROM quality.load_anomalies WHERE state = 'open'",
    )
    .fetch_one(&f.app)
    .await
    .unwrap();
    assert!(
        low > 800.0 && high < 1200.0 && direction == "down",
        "{low} {high}"
    );
    let before: f64 = sqlx::query_scalar("SELECT center FROM quality.load_baselines")
        .fetch_one(&f.app)
        .await
        .unwrap();
    assert!(
        (before - 1000.0).abs() < 20.0,
        "the anomaly was not learned"
    );

    // The page lists the series, its loads and the open anomaly.
    let (status, page) = f
        .call("GET", "/quality/sources/core/monitoring", None)
        .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["series"][0]["table"], TABLE);
    assert_eq!(page["series"][0]["open"], 1);
    assert_eq!(page["series"][0]["loads"][0]["rows_loaded"], 10);
    assert!(page["series"][0]["bands"]["all"].is_array());
    let id = page["anomalies"][0]["id"].as_str().unwrap().to_string();

    // Accepted: folded into the baseline, audited, not open any more.
    let uri = format!("/quality/sources/core/monitoring/anomalies/{id}/accept");
    let (status, _) = f
        .call("POST", &uri, Some(json!({"reason": "cierre de mes"})))
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let after: f64 = sqlx::query_scalar("SELECT center FROM quality.load_baselines")
        .fetch_one(&f.app)
        .await
        .unwrap();
    assert!(after < before, "{before} → {after}");
    let (status, _) = f.call("POST", &uri, Some(json!({}))).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(f.trail.0.lock().unwrap().as_slice(), ["source/core"]);
}

#[tokio::test]
async fn three_loads_far_above_in_a_row_are_a_level_shift() {
    let f = fixture().await;
    for i in 0..6 {
        f.load(i, 1000).await;
    }
    for i in 6..9 {
        f.load(i, 5000).await;
    }
    let v = f.verdicts().await;
    assert_eq!(&v[6..], ["anomaly", "anomaly", "level_shift"]);
    let states: Vec<String> =
        sqlx::query_scalar("SELECT state FROM quality.load_anomalies ORDER BY at")
            .fetch_all(&f.app)
            .await
            .unwrap();
    assert_eq!(states, vec!["level_shift"; 3]);
    let (center, n): (f64, i32) = sqlx::query_as("SELECT center, n FROM quality.load_baselines")
        .fetch_one(&f.app)
        .await
        .unwrap();
    assert!((center - 5000.0).abs() < 1e-6 && n == 3);
}

#[tokio::test]
async fn no_row_is_out_of_range_and_the_settings_go_to_the_document() {
    let f = fixture().await;
    f.load(0, 0).await;
    assert_eq!(f.verdicts().await, ["anomaly"]);
    let body = json!({
        "rules": {"enabled": true, "sensitivity": 4, "weekly_seasonality": true,
                  "warmup_runs": 3, "min_relative_band": 0.2, "zero_is_normal": false},
        "notify": {"mail": true, "bell": false},
        "tables": {TABLE: {"zero_is_normal": true}}
    });
    let (status, out) = f
        .call(
            "PUT",
            "/quality/sources/core/monitoring",
            Some(body.clone()),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{out}");
    let doc = f.docs.0.lock().unwrap().clone().unwrap();
    assert!(doc.starts_with("monitoring:\n") && doc.contains("zero_is_normal: true"));
    // With the table's override, no row is normal now (and seasonal).
    f.load(1, 0).await;
    let slot: String =
        sqlx::query_scalar("SELECT slot FROM quality.load_observations ORDER BY id DESC LIMIT 1")
            .fetch_one(&f.app)
            .await
            .unwrap();
    assert_eq!(slot, "mon");
    assert_eq!(f.verdicts().await, ["anomaly", "empty"]);
    let (status, page) = f
        .call("GET", "/quality/sources/core/monitoring", None)
        .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["settings"]["rules"]["zero_is_normal"], false);
    assert_eq!(page["series"][0]["zero_is_normal"], true);
    assert_eq!(page["series"][0]["zero_from"], "table");
    let mut wrong = body;
    wrong["rules"]["sensitivity"] = json!(0);
    let (status, out) = f
        .call("PUT", "/quality/sources/core/monitoring", Some(wrong))
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(out["error"].as_str().unwrap().contains("sensitivity"));
}

#[tokio::test]
async fn a_files_set_of_new_files_takes_no_new_file_as_empty() {
    let f = fixture().await;
    // While it learns, and once it has learned: never out of range, never
    // learned.
    f.load_of("movs", 0, 0).await;
    for i in 1..6 {
        f.load_of("movs", i, 100).await;
    }
    f.load_of("movs", 6, 0).await;
    let v = f.verdicts().await;
    assert_eq!(v[0], "empty");
    assert_eq!(&v[1..6], vec!["learning"; 5]);
    assert_eq!(v[6], "empty");
    let open: i64 = sqlx::query_scalar("SELECT count(*) FROM quality.load_anomalies")
        .fetch_one(&f.app)
        .await
        .unwrap();
    assert_eq!(open, 0);
    let (center, n): (f64, i32) = sqlx::query_as("SELECT center, n FROM quality.load_baselines")
        .fetch_one(&f.app)
        .await
        .unwrap();
    assert!((center - 100.0).abs() < 1e-6 && n == 5, "{center} {n}");
    let (status, page) = f
        .call("GET", "/quality/sources/entregas/monitoring", None)
        .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert!(page["settings"]["rules"]["zero_is_normal"].is_null());
    assert_eq!(page["series"][0]["table"], "movs");
    assert_eq!(page["series"][0]["kind"], "new_files");
    assert_eq!(page["series"][0]["zero_is_normal"], true);
    assert_eq!(page["series"][0]["zero_from"], "default");
    // The source's own setting wins over the default.
    let body = json!({
        "rules": {"enabled": true, "sensitivity": 3, "weekly_seasonality": false,
                  "warmup_runs": 5, "min_relative_band": 0.1, "zero_is_normal": false},
        "notify": {"mail": true, "bell": true}
    });
    let (status, out) = f
        .call("PUT", "/quality/sources/entregas/monitoring", Some(body))
        .await;
    assert_eq!(status, StatusCode::OK, "{out}");
    f.load_of("movs", 7, 0).await;
    assert_eq!(f.verdicts().await.last().unwrap(), "anomaly");
}

#[tokio::test]
async fn a_rise_of_rejected_rows_is_out_of_range_and_told_in_the_bell() {
    let f = fixture().await;
    for i in 0..6 {
        f.load_with("movs", i, 100, Some(0)).await;
    }
    f.load_with("movs", 6, 100, Some(40)).await;
    assert_eq!(f.verdicts().await[6], "normal", "the rows are as usual");
    let m: Value = sqlx::query_scalar(
        "SELECT measures FROM quality.load_observations ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&f.app)
    .await
    .unwrap();
    assert_eq!(m["rejected_share"]["verdict"], "anomaly", "{m}");
    assert_eq!(m["rejected_share"]["direction"], "up");
    assert!((m["rejected_share"]["value"].as_f64().unwrap() - 40.0 / 140.0).abs() < 1e-9);
    assert!(m["rejected_share"]["high"].as_f64().unwrap() <= 0.03, "{m}");
    assert_eq!(m["duration"]["verdict"], "normal", "{m}");
    let baselines: i64 = sqlx::query_scalar("SELECT count(*) FROM quality.load_measure_baselines")
        .fetch_one(&f.app)
        .await
        .unwrap();
    assert_eq!(baselines, 2, "rejected share and duration");

    // The bell: one notice for the series, removable, naming the share.
    let wanted = quality::notices::reconcile::wanted(&f._db.pool, &Default::default())
        .await
        .unwrap();
    let n = wanted
        .iter()
        .find(|n| n.key == "quality:load-anomaly:entregas:movs")
        .expect("the series' notice");
    assert!(n.removable);
    let es = n.body["detail"]["es"].as_str().unwrap();
    assert!(es.contains("rechazó el 28.6 %"), "{es}");
    // A usual load after: nothing left to tell.
    f.load_with("movs", 7, 100, Some(0)).await;
    let wanted = quality::notices::reconcile::wanted(&f._db.pool, &Default::default())
        .await
        .unwrap();
    assert!(!wanted
        .iter()
        .any(|n| n.key.starts_with("quality:load-anomaly:")));
}

#[tokio::test]
async fn a_source_s_dashboard_check_and_its_watch_keep_each_other() {
    let f = fixture().await;
    let (status, out) = f
        .call("GET", "/quality/sources/entregas/dashboard", None)
        .await;
    assert_eq!(status, StatusCode::OK, "{out}");
    assert_eq!(out["shown"], false);
    assert_eq!(out["chosen"], json!([]));
    assert_eq!(out["manages"], true);
    assert_eq!(out["title"], "Calidad · entregas");
    let (status, out) = f
        .call(
            "PUT",
            "/quality/sources/entregas/dashboard",
            Some(json!({"shown": true})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{out}");
    assert!(f
        .trail
        .0
        .lock()
        .unwrap()
        .contains(&"source/entregas".to_string()));
    // Saving the watch keeps the line; turning it off keeps the watch.
    let body = json!({
        "rules": {"enabled": true, "sensitivity": 4, "weekly_seasonality": true,
                  "warmup_runs": 3, "min_relative_band": 0.2, "zero_is_normal": null},
        "notify": {"mail": true, "bell": true},
        "tables": {}
    });
    let (status, out) = f
        .call("PUT", "/quality/sources/entregas/monitoring", Some(body))
        .await;
    assert_eq!(status, StatusCode::OK, "{out}");
    let doc = f.docs.0.lock().unwrap().clone().unwrap();
    assert!(
        doc.contains("dashboard: [\"movs\"]\n") && doc.contains("monitoring:\n"),
        "{doc}"
    );
    let (_, page) = f
        .call("GET", "/quality/sources/entregas/monitoring", None)
        .await;
    assert_eq!(page["settings"]["rules"]["sensitivity"], 4.0);
    // The analytics module's document: the source and the dataset it maps.
    let internal =
        quality::source_dashboard_api::internal_routes(quality::source_dashboard_api::Internal {
            pool: f.app.clone(),
            documents: f.docs.clone(),
            catalog: Arc::new(Movs),
            tokens: Arc::new(Tokens),
            reports: quality::source_dashboard_api::Reports::global(),
        });
    let ask = |auth: &'static str| {
        let internal = internal.clone();
        async move {
            let req = Request::builder()
                .uri(quality::source_dashboard_api::PATH)
                .header("authorization", auth)
                .body(Body::empty())
                .unwrap();
            let res = internal.oneshot(req).await.unwrap();
            let status = res.status();
            let bytes = axum::body::to_bytes(res.into_body(), usize::MAX)
                .await
                .unwrap();
            (
                status,
                serde_json::from_slice::<Value>(&bytes).unwrap_or(Value::Null),
            )
        }
    };
    let (status, _) = ask("Bearer nobody").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, d) = ask("Bearer token-bi").await;
    assert_eq!(status, StatusCode::OK, "{d}");
    // The fake documents answer every source alike: `core` (no dataset
    // mapped) is left out, `entregas` lists `movs`.
    assert_eq!(
        d,
        json!({"sources": [{"source": "entregas", "title": "Calidad · entregas",
                            "datasets": ["movs"]}]})
    );
    let (status, _) = f
        .call(
            "PUT",
            "/quality/datasets/movs/source-dashboard",
            Some(json!({"shown": false})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "the last table unchecked");
    let doc = f.docs.0.lock().unwrap().clone().unwrap();
    assert!(
        !doc.contains("dashboard") && doc.starts_with("monitoring:\n"),
        "{doc}"
    );
    let (_, d) = ask("Bearer token-bi").await;
    assert_eq!(d, json!({"sources": []}));
    let (status, _) = f
        .call("GET", "/quality/sources/nadie/dashboard", None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_table_is_checked_from_its_page_and_the_source_checks_all_or_none() {
    let f = fixture().await;
    // The table's own check: unchecked by default, checked from its page.
    let (status, t) = f
        .call("GET", "/quality/datasets/movs/source-dashboard", None)
        .await;
    assert_eq!(status, StatusCode::OK, "{t}");
    assert_eq!(t["source"], "entregas");
    assert_eq!(t["shown"], false);
    // (Its state follows BI's word, shared by the tests in this process.)
    assert_eq!(t["others"], 0);
    let (status, out) = f
        .call(
            "PUT",
            "/quality/datasets/movs/source-dashboard",
            Some(json!({"shown": true})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{out}");
    assert_eq!(
        f.docs.0.lock().unwrap().as_deref(),
        Some("dashboard: [\"movs\"]\n")
    );
    let (_, t) = f
        .call("GET", "/quality/datasets/movs/source-dashboard", None)
        .await;
    assert_eq!(t["shown"], true, "{t}");
    let (status, _) = f
        .call("GET", "/quality/datasets/nadie/source-dashboard", None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "mapped from no source");
    // The source's switch: every table, or none.
    let (status, out) = f
        .call(
            "PUT",
            "/quality/sources/entregas/dashboard",
            Some(json!({"shown": false})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{out}");
    assert_eq!(f.docs.0.lock().unwrap().as_deref(), Some(""));
    let (status, out) = f
        .call(
            "PUT",
            "/quality/sources/entregas/dashboard",
            Some(json!({"shown": true})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{out}");
    assert_eq!(
        f.docs.0.lock().unwrap().as_deref(),
        Some("dashboard: [\"movs\"]\n")
    );
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn a_source_s_dashboard_reads_as_bi_says() {
    let f = fixture().await;
    let (status, _) = f
        .call(
            "PUT",
            "/quality/sources/entregas/dashboard",
            Some(json!({"shown": true})),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let internal =
        quality::source_dashboard_api::internal_routes(quality::source_dashboard_api::Internal {
            pool: f.app.clone(),
            documents: f.docs.clone(),
            catalog: Arc::new(Movs),
            tokens: Arc::new(Tokens),
            reports: quality::source_dashboard_api::Reports::global(),
        });
    // BI not heard yet: being made; its word that it holds it: ready.
    let (_, v) = f
        .call("GET", "/quality/sources/entregas/dashboard", None)
        .await;
    assert_eq!(v["state"], "creating", "{v}");
    assert_eq!(v["datasets"], json!(["movs"]));
    assert_eq!(v["chosen"], json!(["movs"]));
    let tell = |auth: &'static str, body: Value| {
        let internal = internal.clone();
        async move {
            let req = Request::builder()
                .method("PUT")
                .uri(quality::source_dashboard_api::STATE_PATH)
                .header("authorization", auth)
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap();
            internal.oneshot(req).await.unwrap().status()
        }
    };
    assert_eq!(
        tell("Bearer nobody", json!({"held": ["entregas"]})).await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        tell(
            "Bearer token-bi",
            json!({"held": [], "error": "no_generic"})
        )
        .await,
        StatusCode::NO_CONTENT
    );
    let (_, v) = f
        .call("GET", "/quality/sources/entregas/dashboard", None)
        .await;
    assert_eq!(v["state"], "failed", "{v}");
    assert_eq!(
        tell("Bearer token-bi", json!({"held": ["entregas"]})).await,
        StatusCode::NO_CONTENT
    );
    let (_, v) = f
        .call("GET", "/quality/sources/entregas/dashboard", None)
        .await;
    assert_eq!(v["state"], "ready", "{v}");
    let (_, l) = f.call("GET", "/quality/source-dashboards", None).await;
    assert_eq!(
        l,
        json!({"sources": [{"source": "entregas", "state": "ready", "datasets": ["movs"]}]}),
        "a BI that does not name its tables: held stands for all"
    );
    // BI naming what its dashboard shows: a table not in it yet is being put in.
    assert_eq!(
        tell(
            "Bearer token-bi",
            json!({"held": ["entregas"], "datasets": {"entregas": ["otra"]}})
        )
        .await,
        StatusCode::NO_CONTENT
    );
    let (_, t) = f
        .call("GET", "/quality/datasets/movs/source-dashboard", None)
        .await;
    assert_eq!(t["state"], "creating", "{t}");
    assert_eq!(t["source_state"], "ready", "{t}");
    let (_, l) = f.call("GET", "/quality/source-dashboards", None).await;
    assert_eq!(
        l,
        json!({"sources": [{"source": "entregas", "state": "ready", "datasets": []}]}),
        "not offered until BI shows it"
    );
    assert_eq!(
        tell(
            "Bearer token-bi",
            json!({"held": ["entregas"], "datasets": {"entregas": ["movs"]}})
        )
        .await,
        StatusCode::NO_CONTENT
    );
    let (_, t) = f
        .call("GET", "/quality/datasets/movs/source-dashboard", None)
        .await;
    assert_eq!(t["state"], "ready", "{t}");
    let (status, l) = f.call("GET", "/quality/source-dashboards", None).await;
    assert_eq!(status, StatusCode::OK, "{l}");
    assert_eq!(
        l,
        json!({"sources": [{"source": "entregas", "state": "ready", "datasets": ["movs"]}]}),
        "the fake documents answer every source alike; `core` maps no table checked"
    );
    let (status, _) = f
        .call(
            "PUT",
            "/quality/sources/entregas/dashboard",
            Some(json!({"shown": false})),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    // Off while BI still holds it: being removed, out of the list.
    let (_, v) = f
        .call("GET", "/quality/sources/entregas/dashboard", None)
        .await;
    assert_eq!(v["state"], "removing", "{v}");
    let (_, l) = f.call("GET", "/quality/source-dashboards", None).await;
    assert_eq!(l, json!({"sources": []}));
}

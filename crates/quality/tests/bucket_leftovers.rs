//! A layers bucket's leftovers (decision 0114, layers per bucket), on an
//! ephemeral PostgreSQL, the catalog and the lake in memory: the tables no
//! dataset owns are listed and dropped with the bucket's name typed again,
//! audited; gold, when no dataset lives there, goes only once gold's
//! install done left the bucket out; a dataset mapped there again takes
//! the bucket back. Synthetic names only.

use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::{Extension, Router};
use contracts::{Access, AuditEntry, AuditTrail, Caller, Module, ModuleRegistry};
use quality::catalog::{Catalog, CatalogSnapshot, DatasetMapping};
use quality::lake::TableCatalog;
use quality::module::QualityModule;
use quality::source_store::Sealer;
use quality_store::module_migrations::PgModuleMigrator;
use serde_json::{json, Value};
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;

/// `ventas` mapped into `datos-a`; nothing into `pruebas`.
struct Main;
#[async_trait::async_trait]
impl Catalog for Main {
    async fn snapshot(&self, _: &str) -> Result<Option<CatalogSnapshot>, String> {
        Ok(None)
    }
    async fn mappings(&self) -> Result<Vec<DatasetMapping>, String> {
        Ok(vec![DatasetMapping {
            dataset: "ventas".into(),
            yaml: "dataset: ventas\nsource: ventas\nbucket: datos-a\nkey: [Id]\nfields:\n  Id: { column: id, type: text }\n".into(),
        }])
    }
}

struct Plain;
impl Sealer for Plain {
    fn seal(&self, plain: &str) -> Result<String, String> {
        Ok(plain.into())
    }
    fn open(&self, sealed: &str) -> Result<String, String> {
        Ok(sealed.into())
    }
}

/// The lake's tables, as `(bucket, namespace, table)`; the namespaces
/// holding views (gold's `v_*`), which keep a namespace with no table; and
/// how many namespace drops the core refuses next.
#[derive(Default)]
struct Lake(
    Mutex<Vec<(String, String, String)>>,
    Mutex<Vec<(String, String)>>,
    Mutex<u32>,
    /// The buckets unmarked since: the core refuses them.
    Mutex<Vec<String>>,
);
#[async_trait::async_trait]
impl TableCatalog for Lake {
    async fn ensure_namespace(&self, _: &str, _: &str) -> Result<(), String> {
        Ok(())
    }
    async fn tables(&self, bucket: &str, namespace: &str) -> Result<Vec<String>, String> {
        let all = self.0.lock().unwrap();
        Ok(all
            .iter()
            .filter(|(b, n, _)| b == bucket && n == namespace)
            .map(|(_, _, t)| t.clone())
            .collect())
    }
    async fn table_prefix(&self, _: &str, _: &str, _: &str) -> Result<Option<String>, String> {
        Ok(None)
    }
    async fn drop_table(&self, bucket: &str, namespace: &str, table: &str) -> Result<bool, String> {
        let mut all = self.0.lock().unwrap();
        let before = all.len();
        all.retain(|(b, n, t)| !(b == bucket && n == namespace && t == table));
        Ok(all.len() < before)
    }
    async fn namespaces(&self, bucket: &str) -> Result<Vec<String>, String> {
        if self.3.lock().unwrap().iter().any(|b| b == bucket) {
            return Err("the lake: the core answered 422: not_a_layers_bucket".into());
        }
        let mut out: Vec<String> = self
            .0
            .lock()
            .unwrap()
            .iter()
            .filter(|(b, _, _)| b == bucket)
            .map(|(_, n, _)| n.clone())
            .chain(
                self.1
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|(b, _)| b == bucket)
                    .map(|(_, n)| n.clone()),
            )
            .collect();
        out.sort();
        out.dedup();
        Ok(out)
    }
    async fn drop_namespace(&self, bucket: &str, namespace: &str) -> Result<bool, String> {
        let mut refuse = self.2.lock().unwrap();
        if *refuse > 0 {
            *refuse -= 1;
            return Err("the lake: 503".into());
        }
        if self.has(bucket, namespace) {
            return Err("the lake: 409 namespace_has_tables".into());
        }
        let mut views = self.1.lock().unwrap();
        let before = views.len();
        views.retain(|(b, n)| !(b == bucket && n == namespace));
        Ok(views.len() < before)
    }
}

impl Lake {
    fn has(&self, bucket: &str, namespace: &str) -> bool {
        self.0
            .lock()
            .unwrap()
            .iter()
            .any(|(b, n, _)| b == bucket && n == namespace)
    }
}

/// An administrator (`all`), or whoever manages one dataset.
struct Who {
    all: bool,
}
impl Access for Who {
    fn can(&self, action: &str, _: &str) -> bool {
        self.all && action == "quality:ManageDatasets"
    }
    fn can_some(&self, action: &str) -> bool {
        action == "quality:ManageDatasets"
    }
    fn can_every(&self, action: &str, kind: &str) -> bool {
        self.all && action == "quality:ManageDatasets" && kind == "dataset"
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
    lake: Arc<Lake>,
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
    sqlx::query("GRANT USAGE ON SCHEMA quality TO app")
        .execute(&db.pool)
        .await
        .unwrap();
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT format('%I.%I', schemaname, tablename) FROM pg_tables WHERE schemaname = 'quality'",
    )
    .fetch_all(&db.pool)
    .await
    .unwrap();
    for t in tables {
        sqlx::query(&format!("ALTER TABLE {t} OWNER TO app"))
            .execute(&db.pool)
            .await
            .unwrap();
    }
    // Gold's last install made both buckets' gold.
    sqlx::query(
        "INSERT INTO quality.jobs (kind, state, parameters, finished_at)
         VALUES ('install', 'done', $1, now())",
    )
    .bind(json!({ "version": "v1", "buckets": [
        { "bucket": "datos-a", "revision": 1 }, { "bucket": "pruebas", "revision": 1 }
    ] }))
    .execute(&db.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO quality.dataset_buckets (dataset, bucket) VALUES ('ventas', 'datos-a')",
    )
    .execute(&db.pool)
    .await
    .unwrap();
    let app = PgPoolOptions::new()
        .max_connections(4)
        .connect_with(options)
        .await
        .unwrap();
    let lake = Arc::new(Lake::default());
    for (b, n, t) in [
        ("datos-a", "quality_gold", "findings"),
        ("datos-a", "ventas_bronze", "ventas"),
        ("datos-a", "viejo_silver", "viejo"),
        ("pruebas", "quality_gold", "findings"),
        ("pruebas", "quality_gold", "run_summary"),
        ("pruebas", "skew_bronze", "t"),
        ("qd-lake", "quality_gold", "findings"),
    ] {
        lake.0.lock().unwrap().push((b.into(), n.into(), t.into()));
    }
    for b in ["datos-a", "pruebas", "qd-lake"] {
        lake.1
            .lock()
            .unwrap()
            .push((b.into(), "quality_gold".into()));
    }
    let router = QualityModule::default()
        .with_tables(lake.clone())
        .with_sources(
            app,
            Arc::new(Plain),
            Some(Arc::new(Main) as Arc<dyn Catalog>),
        )
        .user_router();
    Fixture {
        db,
        router,
        lake,
        log: Arc::default(),
    }
}

impl Fixture {
    async fn ask(&self, all: bool, method: &str, uri: &str, body: Value) -> (StatusCode, Value) {
        let caller = Caller::new(
            "00000000-0000-0000-0000-0000000000a1".into(),
            None,
            "192.0.2.1".into(),
            None,
            Arc::new(Who { all }),
            self.log.clone(),
        );
        let req = Request::builder()
            .method(method)
            .uri(uri)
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

    fn has(&self, bucket: &str, namespace: &str) -> bool {
        self.lake
            .0
            .lock()
            .unwrap()
            .iter()
            .any(|(b, n, _)| b == bucket && n == namespace)
    }
}

#[tokio::test]
async fn a_bucket_s_leftovers_go_and_its_gold_after_an_install_without_it() {
    let f = fixture().await;
    let (s, _) = f
        .ask(false, "GET", "/quality/lake/leftovers", Value::Null)
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, v) = f
        .ask(true, "GET", "/quality/lake/leftovers", Value::Null)
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let buckets = v["buckets"].as_array().unwrap();
    assert_eq!(buckets.len(), 2, "never qd-lake: {v}");
    assert_eq!(buckets[0]["bucket"], "datos-a");
    assert_eq!(buckets[0]["datasets"], json!(["ventas"]));
    assert_eq!(
        buckets[0]["leftovers"],
        json!([{ "namespace": "viejo_silver", "tables": ["viejo"] }]),
        "its gold and ventas' are owned"
    );
    assert_eq!(buckets[1]["bucket"], "pruebas");
    assert_eq!(buckets[1]["leftovers"].as_array().unwrap().len(), 2);

    // The name typed again; qd-lake never.
    let (s, v) = f
        .ask(
            true,
            "DELETE",
            "/quality/lake/leftovers/pruebas",
            json!({ "confirm": "prueba" }),
        )
        .await;
    assert_eq!(
        (s, v["error"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("confirm"))
    );
    let (s, v) = f
        .ask(
            true,
            "DELETE",
            "/quality/lake/leftovers/qd-lake",
            json!({ "confirm": "qd-lake" }),
        )
        .await;
    assert_eq!(
        (s, v["error"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("not_layers"))
    );
    assert!(f.has("qd-lake", "quality_gold"));

    // datos-a: only the deleted dataset's schema goes; nothing retired.
    let (s, v) = f
        .ask(
            true,
            "DELETE",
            "/quality/lake/leftovers/datos-a",
            json!({ "confirm": "datos-a" }),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(
        v,
        json!({ "dropped": ["viejo_silver.viejo"], "gold_pending": false })
    );
    assert!(f.has("datos-a", "quality_gold") && f.has("datos-a", "ventas_bronze"));
}

/// The buckets the listing shows (it answers 200).
async fn listed(f: &Fixture) -> Vec<String> {
    let (s, v) = f
        .ask(true, "GET", "/quality/lake/leftovers", Value::Null)
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    v["buckets"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|b| b["bucket"].as_str().map(String::from))
        .collect()
}

#[tokio::test]
async fn a_bucket_with_no_dataset_is_retired_and_its_gold_goes_after_an_install() {
    let f = fixture().await;
    // pruebas: its bronze at once, its gold retired.
    let (s, v) = f
        .ask(
            true,
            "DELETE",
            "/quality/lake/leftovers/pruebas",
            json!({ "confirm": "pruebas" }),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(
        v,
        json!({ "dropped": ["skew_bronze.t"], "gold_pending": true })
    );
    let last = f.log.0.lock().unwrap().last().cloned().unwrap();
    assert_eq!(last.resource, "lake/bucket/pruebas");
    assert!(
        f.has("pruebas", "quality_gold"),
        "read by every bucket's views still"
    );
    let retired = quality::bucket_leftovers::retired(&f.db.pool)
        .await
        .unwrap();
    assert!(retired.contains("pruebas"));

    // The last install still made it: gold stays.
    let gone = quality::bucket_leftovers::drop_retired_gold(&f.db.pool, f.lake.as_ref())
        .await
        .unwrap();
    assert!(gone.is_empty());
    assert!(f.has("pruebas", "quality_gold"));
    // An install done without it: its gold goes, once.
    sqlx::query(
        "INSERT INTO quality.jobs (kind, state, parameters, finished_at)
         VALUES ('install', 'done', $1, now() + interval '1 second')",
    )
    .bind(json!({ "version": "v2", "buckets": [{ "bucket": "datos-a", "revision": 1 }] }))
    .execute(&f.db.pool)
    .await
    .unwrap();
    // Its tables go; the core refuses the namespace once: kept for the
    // next round, not said free.
    *f.lake.2.lock().unwrap() = 1;
    let gone = quality::bucket_leftovers::drop_retired_gold(&f.db.pool, f.lake.as_ref())
        .await
        .unwrap();
    assert!(gone.is_empty());
    assert!(!f.has("pruebas", "quality_gold"));
    let names = f.lake.namespaces("pruebas").await.unwrap();
    assert_eq!(names, ["quality_gold"], "its views keep the namespace");
    let (_, v) = f
        .ask(true, "GET", "/quality/lake/leftovers", Value::Null)
        .await;
    assert_eq!(v["buckets"][1]["gold_pending"], json!(true));
    // The next round drops the namespace with its views, once.
    let gone = quality::bucket_leftovers::drop_retired_gold(&f.db.pool, f.lake.as_ref())
        .await
        .unwrap();
    assert_eq!(gone, ["pruebas"]);
    assert!(f.lake.namespaces("pruebas").await.unwrap().is_empty());
    let again = quality::bucket_leftovers::drop_retired_gold(&f.db.pool, f.lake.as_ref())
        .await
        .unwrap();
    assert!(again.is_empty());
    assert_eq!(
        f.lake.namespaces("datos-a").await.unwrap(),
        ["quality_gold", "ventas_bronze", "viejo_silver"],
        "a living bucket's gold is never dropped"
    );
    assert!(f.has("datos-a", "quality_gold") && f.has("qd-lake", "quality_gold"));
    let (_, v) = f
        .ask(true, "GET", "/quality/lake/leftovers", Value::Null)
        .await;
    let p = &v["buckets"][1];
    assert_eq!(
        (p["retired"].as_bool(), p["gold_pending"].as_bool()),
        (Some(true), Some(false))
    );
    assert_eq!(p["leftovers"], json!([]));
    let (s, _) = f
        .ask(
            true,
            "DELETE",
            "/quality/lake/leftovers/pruebas",
            json!({ "confirm": "pruebas" }),
        )
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    // Unmarked since: the listing leaves it out instead of failing.
    f.lake.3.lock().unwrap().push("pruebas".into());
    assert_eq!(listed(&f).await, ["datos-a"]);
    f.lake.3.lock().unwrap().clear();

    // A dataset recorded there again takes it back.
    quality::dataset_buckets::record(&f.db.pool, "nuevo", Some("pruebas"), None)
        .await
        .unwrap()
        .unwrap();
    assert!(quality::bucket_leftovers::retired(&f.db.pool)
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn quality_s_own_namespaces_are_not_deleted_as_loose_tables() {
    let f = fixture().await;
    let (s, v) = f
        .ask(
            true,
            "DELETE",
            "/quality/lake/namespaces/quality_gold",
            json!({ "confirm": "quality_gold" }),
        )
        .await;
    assert_eq!(
        (s, v["error"].as_str()),
        (StatusCode::CONFLICT, Some("platform"))
    );
    assert!(f.has("qd-lake", "quality_gold"));
}

/// Right after a dataset is deleted for good, its bucket's gold is a
/// leftover as soon as the deletion says `removed` (its `retract` done),
/// not a minute later when the server's loop settles it; while its gold is
/// still being removed the answer is `dataset_removing` (ask again), never
/// `not_found`.
#[tokio::test]
async fn a_bucket_s_gold_is_a_leftover_the_moment_its_last_dataset_is_removed() {
    let f = fixture().await;
    // `skew` lived in pruebas and was deleted for good; its gold removal
    // is queued.
    sqlx::query(
        "INSERT INTO quality.dataset_buckets (dataset, bucket, chosen_at)
         VALUES ('skew', 'pruebas', now() - interval '1 hour')",
    )
    .execute(&f.db.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO quality.dataset_deletions (dataset, mode, deleted_at)
         VALUES ('skew', 'all', now() - interval '1 minute')",
    )
    .execute(&f.db.pool)
    .await
    .unwrap();
    let job: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO quality.jobs (kind, state, dataset, parameters)
         VALUES ('retract', 'queued', 'skew', '{}') RETURNING id",
    )
    .fetch_one(&f.db.pool)
    .await
    .unwrap();
    // The bronze table goes either way; drop it first so only gold is left.
    f.lake
        .0
        .lock()
        .unwrap()
        .retain(|(b, n, _)| !(b == "pruebas" && n == "skew_bronze"));
    let delete = || {
        f.ask(
            true,
            "DELETE",
            "/quality/lake/leftovers/pruebas",
            json!({ "confirm": "pruebas" }),
        )
    };
    let (s, v) = delete().await;
    assert_eq!(
        (s, v["error"].as_str()),
        (StatusCode::CONFLICT, Some("dataset_removing")),
        "{v}"
    );
    // Its retract done, the minute loop not run yet: gold is a leftover now.
    sqlx::query("UPDATE quality.jobs SET state = 'done', finished_at = now() WHERE id = $1")
        .bind(job)
        .execute(&f.db.pool)
        .await
        .unwrap();
    let (_, v) = f
        .ask(true, "GET", "/quality/lake/leftovers", Value::Null)
        .await;
    let pruebas = v["buckets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["bucket"] == "pruebas")
        .cloned()
        .unwrap();
    assert_eq!(pruebas["datasets"], json!([]), "{v}");
    let (s, v) = delete().await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v, json!({ "dropped": [], "gold_pending": true }));
}

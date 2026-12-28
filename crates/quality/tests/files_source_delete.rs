//! Deleting a files source (decision 0114, the user's ruling of
//! 2026-12-21) on an ephemeral PostgreSQL, the lake's objects in memory:
//! its name typed again, refused while a mapping reads it; its landed
//! files, layouts, conversions, picks and loads go in the deletion's
//! transaction, another source's stay; its objects under
//! `quality/landing/<source>/` go, a neighbour's prefix stays; a lake that
//! fails leaves the removal pending, a same-named source refused until the
//! server's minute loop finishes it. Synthetic values only.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::{Extension, Router};
use contracts::{Access, AuditEntry, AuditTrail, Caller, Change, Module, ModuleRegistry};
use quality::catalog::{Catalog, CatalogSnapshot, DatasetMapping};
use quality::files_api::LakeFiles;
use quality::files_source_delete;
use quality::module::QualityModule;
use quality::source_store::Sealer;
use quality_store::module_migrations::PgModuleMigrator;
use serde_json::{json, Value};
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use tower::ServiceExt;

/// The lake's objects, in memory; deletions fail while `failing`.
#[derive(Default)]
struct Objects {
    held: Mutex<BTreeMap<String, Vec<u8>>>,
    failing: AtomicBool,
}

#[async_trait::async_trait]
impl LakeFiles for Objects {
    async fn put_file(&self, _: &str, _: &Path, _: u64, _: &str) -> Result<bool, String> {
        Err("not here".into())
    }
    async fn head_bytes(&self, _: &str, _: u64) -> Result<Option<Vec<u8>>, String> {
        Ok(None)
    }
    async fn get_file(&self, _: &str, _: &Path) -> Result<bool, String> {
        Ok(false)
    }
    async fn list_under(
        &self,
        prefix: &str,
        _: Option<&str>,
    ) -> Result<(Vec<String>, Option<String>), String> {
        let held = self.held.lock().unwrap();
        Ok((
            held.keys()
                .filter(|k| k.starts_with(prefix))
                .cloned()
                .collect(),
            None,
        ))
    }
    async fn delete(&self, key: &str) -> Result<(), String> {
        if self.failing.load(Ordering::SeqCst) {
            return Err("the lake: removing: HTTP 403".into());
        }
        self.held.lock().unwrap().remove(key);
        Ok(())
    }
}

struct Mirror;
impl Sealer for Mirror {
    fn seal(&self, plain: &str) -> Result<String, String> {
        Ok(format!("sealed:{plain}"))
    }
    fn open(&self, sealed: &str) -> Result<String, String> {
        Ok(sealed.trim_start_matches("sealed:").to_string())
    }
}

struct Manager;
impl Access for Manager {
    fn can(&self, action: &str, resource: &str) -> bool {
        resource.starts_with("source/")
            && matches!(action, "quality:ViewSources" | "quality:ManageSources")
    }
    fn can_some(&self, action: &str) -> bool {
        self.can(action, "source/x")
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

struct Mappings(Vec<DatasetMapping>);
#[async_trait::async_trait]
impl Catalog for Mappings {
    async fn snapshot(&self, _: &str) -> Result<Option<CatalogSnapshot>, String> {
        Ok(None)
    }
    async fn mappings(&self) -> Result<Vec<DatasetMapping>, String> {
        Ok(self.0.clone())
    }
}

fn reading(dataset: &str, source: &str) -> DatasetMapping {
    DatasetMapping {
        dataset: dataset.into(),
        yaml: format!(
            "dataset: {dataset}\nsource: {dataset}\nfrom: {{ source: {source}, table: diario.movs }}\n\
             key: [id]\nfields:\n  id: {{ column: id, type: text }}\n"
        ),
    }
}

struct Fixture {
    _db: testkit::TestDb,
    pool: PgPool,
    router: Router,
    lake: Arc<Objects>,
    log: Arc<Log>,
}

const SHA_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SHA_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

async fn fixture(mappings: Vec<DatasetMapping>) -> Fixture {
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
    let seed = [
        "GRANT USAGE ON SCHEMA quality TO app".to_string(),
        "GRANT ALL ON ALL TABLES IN SCHEMA quality TO app".into(),
        "GRANT ALL ON ALL SEQUENCES IN SCHEMA quality TO app".into(),
        "GRANT EXECUTE ON ALL FUNCTIONS IN SCHEMA quality TO app".into(),
        "ALTER TABLE quality.sources OWNER TO app".into(),
        "ALTER TABLE quality.source_engines OWNER TO app".into(),
        "ALTER TABLE quality.source_catalogs OWNER TO app".into(),
        "ALTER TABLE quality.jobs OWNER TO app".into(),
        "INSERT INTO quality.sources (name, driver, fields, secrets) \
         VALUES ('entregas', 'files', '{}', 'sealed:{}'), \
                ('entregas_2', 'files', '{}', 'sealed:{}')"
            .into(),
        // One file of each source, its layout, conversion, pick and load.
        format!(
            "INSERT INTO quality.source_files (source, folder, name, sha256, size, key, landed_by) \
             VALUES ('entregas', 'diario', 'movs_1.csv', '{SHA_A}', 10, \
                     'quality/landing/entregas/raw/diario/{SHA_A}/movs_1.csv', 'a1'), \
                    ('entregas_2', 'diario', 'movs_1.csv', '{SHA_B}', 10, \
                     'quality/landing/entregas_2/raw/diario/{SHA_B}/movs_1.csv', 'a1')"
        ),
        "INSERT INTO quality.source_file_layouts \
         (source, series, part, folder, pattern, layout, fingerprint, saved_by) \
         VALUES ('entregas', 'diario', 'movs', 'diario', '', '{}', 'f', 'a1'), \
                ('entregas_2', 'diario', 'movs', 'diario', '', '{}', 'f', 'a1')"
            .into(),
        format!(
            "INSERT INTO quality.file_conversions \
             (source, series, part, sha256, fingerprint, name, key, tally) \
             VALUES ('entregas', 'diario', 'movs', '{SHA_A}', 'f', 'movs_1.csv', \
                     'quality/landing/entregas/conv/{SHA_A}.parquet', '{{}}'), \
                    ('entregas_2', 'diario', 'movs', '{SHA_B}', 'f', 'movs_1.csv', \
                     'quality/landing/entregas_2/conv/{SHA_B}.parquet', '{{}}')"
        ),
        format!(
            "INSERT INTO quality.file_picks (dataset, cut, run, name, sha256, key, seq) \
             VALUES ('movs', '2026-12-20', 'r1', 'movs_1.csv', '{SHA_A}', \
                     'quality/landing/entregas/conv/{SHA_A}.parquet', 1), \
                    ('movs_2', '2026-12-20', 'r2', 'movs_1.csv', '{SHA_B}', \
                     'quality/landing/entregas_2/conv/{SHA_B}.parquet', 2)"
        ),
        format!(
            "INSERT INTO quality.file_loads (dataset, cut, load, name, sha256, seq) \
             VALUES ('movs', '2026-12-20', 'r1', 'movs_1.csv', '{SHA_A}', 1), \
                    ('movs_2', '2026-12-20', 'r2', 'movs_1.csv', '{SHA_B}', 2)"
        ),
    ];
    for sql in &seed {
        sqlx::query(sql).execute(&db.pool).await.unwrap();
    }
    let pool = PgPoolOptions::new()
        .max_connections(4)
        .connect_with(options)
        .await
        .unwrap();
    let lake = Arc::new(Objects::default());
    {
        let mut held = lake.held.lock().unwrap();
        for k in [
            format!("quality/landing/entregas/raw/diario/{SHA_A}/movs_1.csv"),
            format!("quality/landing/entregas/conv/{SHA_A}.parquet"),
            "quality/landing/entregas/rejects/x.parquet".into(),
            "quality/landing/entregas/_hive/diario/movs/part.parquet".into(),
            format!("quality/landing/entregas_2/raw/diario/{SHA_B}/movs_1.csv"),
        ] {
            held.insert(k, b"synthetic".to_vec());
        }
    }
    let catalog: Arc<dyn Catalog> = Arc::new(Mappings(mappings));
    let router = QualityModule::default()
        .with_sources(pool.clone(), Arc::new(Mirror), Some(catalog))
        .with_lake_files(lake.clone())
        .user_router();
    Fixture {
        _db: db,
        pool,
        router,
        lake,
        log: Arc::new(Log::default()),
    }
}

impl Fixture {
    async fn call(&self, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        let caller = Caller::new(
            "00000000-0000-0000-0000-0000000000a1".into(),
            None,
            "192.0.2.1".into(),
            None,
            Arc::new(Manager),
            self.log.clone(),
        );
        let mut req = Request::builder().method(method).uri(uri);
        let body = match body {
            Some(b) => {
                req = req.header("content-type", "application/json");
                Body::from(b.to_string())
            }
            None => Body::empty(),
        };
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

    async fn count(&self, table: &str, source: &str) -> i64 {
        let column = if table == "file_picks" || table == "file_loads" {
            "sha256"
        } else {
            "source"
        };
        let value = match (column, source) {
            ("sha256", "entregas") => SHA_A,
            ("sha256", _) => SHA_B,
            _ => source,
        };
        // `movs_3`'s rows are another source's (counted apart).
        let others = if column == "sha256" {
            " AND dataset <> 'movs_3'"
        } else {
            ""
        };
        sqlx::query_scalar(&format!(
            "SELECT count(*) FROM quality.{table} WHERE {column} = $1{others}"
        ))
        .bind(value)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    fn keys(&self) -> Vec<String> {
        self.lake.held.lock().unwrap().keys().cloned().collect()
    }
}

const TABLES: [&str; 5] = [
    "source_files",
    "source_file_layouts",
    "file_conversions",
    "file_picks",
    "file_loads",
];

#[tokio::test]
async fn a_files_source_goes_with_its_files_rows_and_lake_objects_only_when_typed() {
    let f = fixture(Vec::new()).await;
    let uri = "/quality/sources/entregas";
    // Not typed, or typed wrong: nothing goes.
    assert_eq!(
        f.call("DELETE", uri, None).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let (status, body) = f
        .call("DELETE", uri, Some(json!({ "confirm": "entrega" })))
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body, json!({ "error": "confirm" }));
    for t in TABLES {
        assert_eq!(f.count(t, "entregas").await, 1, "{t}");
    }

    // Another source's dataset read a file of the same name and content as
    // one of `entregas`: it is that source's, and stays.
    for sql in [
        format!(
            "INSERT INTO quality.file_picks (dataset, cut, run, name, sha256, key, seq, source) \
             VALUES ('movs_3', '2026-12-20', 'r3', 'movs_1.csv', '{SHA_A}', \
                     'quality/landing/entregas_2/conv/{SHA_A}.parquet', 3, 'entregas_2')"
        ),
        format!(
            "INSERT INTO quality.file_loads (dataset, cut, load, name, sha256, seq, source) \
             VALUES ('movs_3', '2026-12-20', 'r3', 'movs_1.csv', '{SHA_A}', 3, 'entregas_2')"
        ),
    ] {
        sqlx::query(&sql).execute(&f.pool).await.unwrap();
    }

    let (status, body) = f
        .call("DELETE", uri, Some(json!({ "confirm": "entregas" })))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["forgotten"],
        json!({ "files": 1, "layouts": 1, "conversions": 1, "datasets": ["movs"] })
    );
    assert_eq!(body["lake"]["lake"], json!("done"));
    assert_eq!(body["lake"]["objects_removed"], json!(4));
    for t in TABLES {
        assert_eq!(f.count(t, "entregas").await, 0, "{t}");
        // Its neighbour's rows stay.
        assert_eq!(f.count(t, "entregas_2").await, 1, "{t}");
    }
    // A dataset of another source holding the same file keeps its picks and loads.
    for t in ["file_picks", "file_loads"] {
        let n: i64 = sqlx::query_scalar(&format!(
            "SELECT count(*) FROM quality.{t} WHERE dataset = 'movs_3'"
        ))
        .fetch_one(&f.pool)
        .await
        .unwrap();
        assert_eq!(n, 1, "{t}");
    }
    assert_eq!(
        f.keys(),
        [format!(
            "quality/landing/entregas_2/raw/diario/{SHA_B}/movs_1.csv"
        )]
    );
    // Audited as a deletion of the source.
    let log = f.log.0.lock().unwrap().clone();
    assert!(log
        .iter()
        .any(|e| e.resource == "source/entregas" && e.change == Change::Deleted));
    // Done: no pending row; asked again, it is gone.
    assert!(files_source_delete::pending(&f.pool, "entregas")
        .await
        .unwrap()
        .is_none());
    assert_eq!(
        f.call("DELETE", uri, Some(json!({ "confirm": "entregas" })))
            .await
            .0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn a_files_source_a_mapping_reads_is_not_deleted() {
    let f = fixture(vec![reading("movs", "entregas")]).await;
    let (status, body) = f
        .call(
            "DELETE",
            "/quality/sources/entregas",
            Some(json!({ "confirm": "entregas" })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["datasets"], json!(["movs"]));
    for t in TABLES {
        assert_eq!(f.count(t, "entregas").await, 1, "{t}");
    }
    assert_eq!(f.keys().len(), 5);
}

#[tokio::test]
async fn a_lake_that_fails_leaves_the_removal_pending_until_the_minute_loop_ends_it() {
    let f = fixture(Vec::new()).await;
    f.lake.failing.store(true, Ordering::SeqCst);
    let (status, body) = f
        .call(
            "DELETE",
            "/quality/sources/entregas",
            Some(json!({ "confirm": "entregas" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["lake"]["lake"], json!("pending"));
    assert!(body["lake"]["error"].as_str().is_some());
    // Its rows went in the deletion; its objects are still there.
    assert_eq!(f.count("source_files", "entregas").await, 0);
    assert_eq!(f.keys().len(), 5);
    // A same-named source waits until its objects are gone.
    let new = json!({ "driver": "files", "fields": {}, "secrets": {} });
    let (status, body) = f
        .call("PUT", "/quality/sources/entregas", Some(new.clone()))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"], json!("source_deleting"));

    // Not due yet: the loop leaves it.
    let lake: Arc<dyn LakeFiles> = f.lake.clone();
    f.lake.failing.store(false, Ordering::SeqCst);
    assert!(files_source_delete::retry_due(&f.pool, &lake)
        .await
        .unwrap()
        .is_empty());
    sqlx::query("UPDATE quality.source_deletions SET next_try_at = now()")
        .execute(&f.pool)
        .await
        .unwrap();
    let done = files_source_delete::retry_due(&f.pool, &lake)
        .await
        .unwrap();
    assert_eq!(done.len(), 1);
    assert_eq!(done[0].lake, "done");
    assert_eq!(done[0].objects_removed, 4);
    assert_eq!(f.keys().len(), 1);
    let (tries, error): (i32, Option<String>) = sqlx::query_as(
        "SELECT tries, last_error FROM quality.source_deletions WHERE source = 'entregas'",
    )
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!((tries, error), (2, None));
    // Now a new source by that name starts empty.
    let (status, body) = f.call("PUT", "/quality/sources/entregas", Some(new)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(f.count("source_files", "entregas").await, 0);
}

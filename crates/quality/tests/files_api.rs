//! Files landed on a files source (decision 0114, point 4) on an ephemeral
//! PostgreSQL, the lake's objects in memory, driven with the `Caller` the
//! server would put in each request: landed, audited and recorded with
//! its SHA-256; the same content again changes nothing; other content
//! under the name refused unless replaced (audited as a change); refused
//! without `quality:LandFiles`, on another kind of source, past the size
//! cap; a service account's landing names it. Synthetic values only.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::{Extension, Router};
use contracts::{Access, AuditEntry, AuditTrail, Caller, Change, ModuleRegistry};
use quality::files_api::{self, LakeFiles};
use quality::module::QualityModule;
use quality_store::module_migrations::PgModuleMigrator;
use serde_json::Value;
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use tower::ServiceExt;

/// The lake's objects, in memory.
#[derive(Default)]
struct Objects(Mutex<BTreeMap<String, Vec<u8>>>);

#[async_trait::async_trait]
impl LakeFiles for Objects {
    async fn put_file(&self, key: &str, path: &Path, _: u64, _: &str) -> Result<bool, String> {
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        let mut held = self.0.lock().unwrap();
        if held.contains_key(key) {
            return Ok(false);
        }
        held.insert(key.into(), bytes);
        Ok(true)
    }
    async fn head_bytes(&self, key: &str, len: u64) -> Result<Option<Vec<u8>>, String> {
        let held = self.0.lock().unwrap();
        Ok(held
            .get(key)
            .map(|b| b[..b.len().min(len as usize)].to_vec()))
    }
    async fn get_file(&self, key: &str, path: &Path) -> Result<bool, String> {
        let held = self.0.lock().unwrap();
        match held.get(key) {
            Some(b) => std::fs::write(path, b)
                .map(|()| true)
                .map_err(|e| e.to_string()),
            None => Ok(false),
        }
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
struct Log(Mutex<Vec<(Option<String>, AuditEntry)>>);
#[async_trait::async_trait]
impl AuditTrail for Log {
    async fn record(&self, caller: &Caller, entry: &AuditEntry) -> Result<(), String> {
        self.0
            .lock()
            .unwrap()
            .push((caller.service_account.clone(), entry.clone()));
        Ok(())
    }
}

const LANDER: &[&str] = &["quality:ViewSources", "quality:LandFiles"];
const MANAGER: &[&str] = &[
    "quality:ViewSources",
    "quality:ManageSources",
    "quality:LandFiles",
];
const VIEWER: &[&str] = &["quality:ViewSources", "quality:ManageSources"];

/// The directory's e-mails (synthetic).
struct Names;

#[async_trait::async_trait]
impl quality::files::AccountNames for Names {
    async fn emails(&self) -> Result<BTreeMap<String, String>, String> {
        Ok(BTreeMap::from([(
            "00000000-0000-0000-0000-0000000000a3".to_string(),
            "manager@example.test".to_string(),
        )]))
    }
}

struct Fixture {
    _db: testkit::TestDb,
    pool: PgPool,
    router: Router,
    log: Arc<Log>,
    lake: Arc<Objects>,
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
        "ALTER TABLE quality.source_files OWNER TO app",
        "ALTER TABLE quality.source_file_layouts OWNER TO app",
        "ALTER TABLE quality.jobs OWNER TO app",
        "GRANT ALL ON ALL TABLES IN SCHEMA quality TO app",
        "GRANT ALL ON ALL SEQUENCES IN SCHEMA quality TO app",
        "GRANT EXECUTE ON ALL FUNCTIONS IN SCHEMA quality TO app",
        "INSERT INTO quality.sources (name, driver, fields, secrets) \
         VALUES ('entregas', 'files', '{}', 'sealed:{}'), \
                ('base', 'sqlserver', '{\"host\": \"db.example\"}', 'sealed:{}')",
    ] {
        sqlx::query(sql).execute(&db.pool).await.unwrap();
    }
    let pool = PgPoolOptions::new()
        .max_connections(4)
        .connect_with(options)
        .await
        .unwrap();
    let lake = Arc::new(Objects::default());
    let router = files_api::routes_capped(
        pool.clone(),
        Some(lake.clone()),
        16384,
        Some(Arc::new(Names)),
    );
    Fixture {
        _db: db,
        pool,
        router,
        log: Arc::new(Log::default()),
        lake,
    }
}

impl Fixture {
    async fn put(
        &self,
        holds: &[&'static str],
        service_account: Option<&str>,
        uri: &str,
        body: impl Into<Body>,
    ) -> (StatusCode, Value) {
        let caller = Caller::new(
            "00000000-0000-0000-0000-0000000000a1".into(),
            service_account.map(str::to_string),
            "192.0.2.1".into(),
            None,
            Arc::new(Holds(holds.iter().copied().collect())),
            self.log.clone(),
        );
        let req = Request::builder()
            .method("PUT")
            .uri(uri)
            .body(body.into())
            .unwrap();
        self.send(caller, req).await
    }

    async fn send(&self, caller: Caller, req: Request<Body>) -> (StatusCode, Value) {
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

    async fn json(
        &self,
        holds: &[&'static str],
        method: &str,
        uri: &str,
        body: Value,
    ) -> (StatusCode, Value) {
        let caller = Caller::new(
            "00000000-0000-0000-0000-0000000000a3".into(),
            None,
            "192.0.2.1".into(),
            None,
            Arc::new(Holds(holds.iter().copied().collect())),
            self.log.clone(),
        );
        let req = Request::builder()
            .method(method)
            .uri(uri)
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        self.send(caller, req).await
    }

    async fn rows(&self) -> Vec<(String, String, Option<String>)> {
        sqlx::query_as("SELECT name, state, service_account FROM quality.source_files ORDER BY seq")
            .fetch_all(&self.pool)
            .await
            .unwrap()
    }
}

const URI: &str = "/quality/sources/entregas/files/diario/movs_20261220.csv";
const FIRST: &str = "id;valor\n1;10,5\n";
const SECOND: &str = "id;valor\n1;11,5\n";

#[tokio::test]
async fn a_file_lands_once_and_is_replaced_only_when_asked() {
    let f = fixture().await;
    let (status, out) = f.put(LANDER, None, URI, FIRST).await;
    assert_eq!(status, StatusCode::CREATED, "{out}");
    assert_eq!(out["outcome"], "landed");
    assert_eq!(out["size"], FIRST.len());
    let sha = out["sha256"].as_str().unwrap().to_string();
    {
        let objects = f.lake.0.lock().unwrap();
        let (key, bytes) = objects.iter().next().unwrap();
        assert!(
            key.starts_with("quality/landing/entregas/diario/raw/"),
            "{key}"
        );
        assert!(key.ends_with(&format!("/{sha}/movs_20261220.csv")), "{key}");
        assert_eq!(bytes, FIRST.as_bytes());
    }

    let (status, out) = f.put(LANDER, None, URI, FIRST).await;
    assert_eq!(
        (status, out["outcome"].as_str()),
        (StatusCode::OK, Some("unchanged"))
    );

    let (status, out) = f.put(LANDER, None, URI, SECOND).await;
    assert_eq!(
        (status, out["error"].as_str()),
        (StatusCode::CONFLICT, Some("file_exists"))
    );

    let (status, out) = f
        .put(
            LANDER,
            Some("etl-nocturno"),
            &format!("{URI}?replace=true"),
            SECOND,
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{out}");
    assert_eq!(out["outcome"], "replaced");

    assert_eq!(
        f.rows().await,
        vec![
            ("movs_20261220.csv".into(), "replaced".into(), None),
            (
                "movs_20261220.csv".into(),
                "current".into(),
                Some("etl-nocturno".into())
            ),
        ]
    );
    {
        let log = f.log.0.lock().unwrap();
        assert_eq!(log.len(), 2);
        assert_eq!(log[0].1.action, "quality:LandFiles");
        assert_eq!(
            log[0].1.resource,
            "source/entregas/file/diario/movs_20261220.csv"
        );
        assert!(matches!(log[0].1.change, Change::Created));
        assert!(matches!(log[1].1.change, Change::Changed));
        assert_eq!(log[1].0.as_deref(), Some("etl-nocturno"));
        assert_eq!(
            f.lake.0.lock().unwrap().len(),
            2,
            "the replaced file is kept"
        );
    }

    // The first content landed again: the file of its name, landed last
    // (ordered by seq: what a cut takes as the name's file).
    let (status, out) = f
        .put(LANDER, None, &format!("{URI}?replace=true"), FIRST)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{out}");
    assert_eq!(out["outcome"], "replaced");
    assert_eq!(
        f.rows().await,
        vec![
            (
                "movs_20261220.csv".into(),
                "replaced".into(),
                Some("etl-nocturno".into())
            ),
            ("movs_20261220.csv".into(), "current".into(), None),
        ]
    );
}

#[tokio::test]
async fn landing_is_refused_without_the_permission_elsewhere_and_past_the_cap() {
    let f = fixture().await;
    let (status, out) = f.put(VIEWER, None, URI, FIRST).await;
    assert_eq!(
        (status, out["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("forbidden"))
    );
    let (status, _) = f
        .put(
            LANDER,
            None,
            "/quality/sources/base/files/diario/a.csv",
            FIRST,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = f
        .put(
            LANDER,
            None,
            "/quality/sources/entregas/files/Diario/a.csv",
            FIRST,
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, _) = f
        .put(
            LANDER,
            None,
            "/quality/sources/entregas/files/diario/.a",
            FIRST,
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let big = "x".repeat(16385);
    let (status, out) = f.put(LANDER, None, URI, big).await;
    assert_eq!(
        (status, out["error"].as_str()),
        (StatusCode::PAYLOAD_TOO_LARGE, Some("file_too_large"))
    );
    assert!(f.rows().await.is_empty());
    assert!(f.log.0.lock().unwrap().is_empty());
    assert!(f.lake.0.lock().unwrap().is_empty());
}

#[tokio::test]
async fn the_files_are_listed_to_whoever_views_the_source() {
    let f = fixture().await;
    f.put(LANDER, None, URI, FIRST).await;
    let caller = Caller::new(
        "00000000-0000-0000-0000-0000000000a2".into(),
        None,
        "192.0.2.1".into(),
        None,
        Arc::new(Holds(["quality:ViewSources"].into_iter().collect())),
        f.log.clone(),
    );
    let req = Request::builder()
        .uri("/quality/sources/entregas/files")
        .body(Body::empty())
        .unwrap();
    let (status, list) = f.send(caller, req).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let list = list.as_array().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["folder"], "diario");
    assert_eq!(list[0]["state"], "current");
}

/// A synthetic delivery: Windows-1252 (`ó` as 0xF3), `;`, decimal comma.
fn delivery() -> Vec<u8> {
    let mut text = b"nombre;documento;valor;fecha\n".to_vec();
    for i in 1..=40 {
        text.extend_from_slice(b"Ram");
        text.push(0xF3);
        text.extend_from_slice(format!("n;{i};{i},50;0{}/12/2026\n", 1 + i % 9).as_bytes());
    }
    text
}

#[tokio::test]
async fn a_layout_is_guessed_saved_confirmed_and_lists_the_source_again() {
    let f = fixture().await;
    let (status, _) = f
        .put(
            LANDER,
            None,
            "/quality/sources/entregas/files/diario/movs_20261220.csv",
            delivery(),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let detect = serde_json::json!({ "folder": "diario", "name": "movs_20261220.csv" });
    let uri = "/quality/sources/entregas/layouts/detect";
    let (status, _) = f.json(LANDER, "POST", uri, detect.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, guess) = f.json(MANAGER, "POST", uri, detect).await;
    assert_eq!(status, StatusCode::OK, "{guess}");
    assert_eq!(guess["suggestion"]["series"], "movs");
    assert_eq!(guess["suggestion"]["pattern"], "movs_{yyyymmdd}.csv");
    assert_eq!(guess["layout"]["encoding"]["value"], "windows-1252");
    assert_eq!(guess["layout"]["encoding"]["origin"], "detected");
    assert_eq!(
        guess["columns"],
        serde_json::json!(["nombre", "documento", "valor", "fecha"])
    );

    let save = serde_json::json!({
        "folder": "diario",
        "pattern": "movs_{yyyymmdd}.csv",
        "layout": guess["layout"],
        "detected_from": "movs_20261220.csv",
    });
    let uri = "/quality/sources/entregas/layouts/movs/movs";
    let (status, saved) = f.json(MANAGER, "PUT", uri, save.clone()).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["layout"]["header"]["origin"], "confirmed");
    // The PUT names who saved it as the list does.
    assert_eq!(saved["saved_by_email"], "manager@example.test");
    assert_eq!(saved["fingerprint"].as_str().unwrap().len(), 12);
    let (status, _) = f.json(MANAGER, "PUT", uri, save).await;
    assert_eq!(status, StatusCode::OK);
    let bad =
        serde_json::json!({ "folder": "diario", "pattern": "{x}", "layout": guess["layout"] });
    let (status, out) = f.json(MANAGER, "PUT", uri, bad).await;
    assert_eq!(
        (status, out["error"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("pattern"))
    );

    let listings: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM quality.jobs WHERE kind = 'tables' AND parameters->>'source' = 'entregas'",
    )
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(listings, 2, "each save lists the source again");
    let log = f.log.0.lock().unwrap();
    let layouts: Vec<_> = log
        .iter()
        .filter(|(_, e)| e.resource.contains("/layout/"))
        .collect();
    assert_eq!(layouts.len(), 2);
    assert_eq!(layouts[0].1.resource, "source/entregas/layout/movs/movs/v1");
    assert!(matches!(layouts[0].1.change, Change::Created));
    assert!(matches!(layouts[1].1.change, Change::Changed));
}

#[tokio::test]
async fn a_real_world_name_lands_in_nfc_and_a_binary_is_refused_by_content() {
    let f = fixture().await;
    // "Información Bogotá (1).csv", sent decomposed and percent-encoded.
    let sent = "Informacio%CC%81n%20Bogota%CC%81%20(1).csv";
    let uri = format!("/quality/sources/entregas/files/diario/{sent}");
    let (status, out) = f.put(LANDER, None, &uri, FIRST).await;
    assert_eq!(status, StatusCode::CREATED, "{out}");
    assert_eq!(out["name"], "Información Bogotá (1).csv");
    let rows = f.rows().await;
    assert_eq!(rows[0].0, "Información Bogotá (1).csv");
    let keys: Vec<String> = f.lake.0.lock().unwrap().keys().cloned().collect();
    assert!(keys[0].ends_with("/Información Bogotá (1).csv"), "{keys:?}");
    // The same name written precomposed is the same file.
    let uri = "/quality/sources/entregas/files/diario/Informaci%C3%B3n%20Bogot%C3%A1%20(1).csv";
    let (status, out) = f.put(LANDER, None, uri, FIRST).await;
    assert_eq!(
        (status, out["outcome"].as_str()),
        (StatusCode::OK, Some("unchanged"))
    );
    for bad in [
        "a%2Fb.csv",
        "%20a.csv",
        "a.csv%20",
        "a..csv",
        "a%09b.csv",
        "a'b.csv",
    ] {
        let uri = format!("/quality/sources/entregas/files/diario/{bad}");
        let (status, out) = f.put(LANDER, None, &uri, FIRST).await;
        assert_eq!(
            (status, out["error"].as_str()),
            (StatusCode::UNPROCESSABLE_ENTITY, Some("file_name")),
            "{bad}"
        );
    }
    // A Parquet file, a binary: refused, named, what is read listed.
    for (name, body, format) in [
        (
            "movimientos.parquet",
            b"PAR1\x15\x04\x15\x80".to_vec(),
            "parquet",
        ),
        ("datos.txt", b"id;v\n1;\x00\x01\x02\n".to_vec(), "binary"),
    ] {
        let uri = format!("/quality/sources/entregas/files/diario/{name}");
        let (status, out) = f.put(LANDER, None, &uri, body).await;
        assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE, "{name}");
        assert_eq!(out["error"], "file_format_not_supported");
        assert_eq!(out["format"], format);
        assert_eq!(
            out["accepted"],
            serde_json::json!(["csv", "tsv", "txt", "xlsx", "xls", "ods"])
        );
    }
    assert_eq!(f.rows().await.len(), 1, "nothing refused was kept");
    assert_eq!(f.lake.0.lock().unwrap().len(), 1);
    // An empty file is text: it lands.
    let uri = "/quality/sources/entregas/files/diario/vacio.csv";
    let (status, _) = f.put(LANDER, None, uri, Vec::<u8>::new()).await;
    assert_eq!(status, StatusCode::CREATED);
}

#[tokio::test]
async fn a_workbook_lands_and_its_sheets_are_listed_and_guessed() {
    let f = fixture().await;
    let xlsx = include_bytes!("../../quality-files/tests/fixtures/libro.xlsx").to_vec();
    // Named .csv or .xlsx, a workbook is read by its content.
    let (status, out) = f
        .put(
            LANDER,
            None,
            "/quality/sources/entregas/files/diario/libro.csv",
            xlsx,
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{out}");
    let uri = "/quality/sources/entregas/layouts/detect";
    let ask = serde_json::json!({ "folder": "diario", "name": "libro.csv" });
    let (status, guess) = f.json(MANAGER, "POST", uri, ask).await;
    assert_eq!(status, StatusCode::OK, "{guess}");
    let sheets: Vec<&str> = guess["sheets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap())
        .collect();
    assert_eq!(sheets, ["clientes", "reporte", "calculos", "vacia"]);
    assert_eq!(guess["layout"]["format"]["format"], "sheet");
    assert_eq!(guess["layout"]["format"]["sheet"]["value"], "clientes");
    assert_eq!(guess["suggestion"]["part"], "clientes");
    let ask = serde_json::json!({ "folder": "diario", "name": "libro.csv", "sheet": "reporte" });
    let (_, guess) = f.json(MANAGER, "POST", uri, ask).await;
    assert_eq!(guess["layout"]["format"]["first_row"]["value"], 4);
    assert_eq!(guess["columns"], serde_json::json!(["codigo", "valor"]));
    let ask = serde_json::json!({ "folder": "diario", "name": "libro.csv", "sheet": "no" });
    let (status, out) = f.json(MANAGER, "POST", uri, ask).await;
    assert_eq!(
        (status, out["error"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("sheet_gone"))
    );
    // Saved as a part of its series, the sheet's place confirmed.
    let save = serde_json::json!({ "folder": "diario", "pattern": "libro.csv", "layout": guess["layout"] });
    let (status, saved) = f
        .json(
            MANAGER,
            "PUT",
            "/quality/sources/entregas/layouts/libro/reporte",
            save,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(
        saved["layout"]["format"]["first_row"]["origin"],
        "confirmed"
    );
}

#[tokio::test]
async fn the_header_switch_reads_the_file_again_and_fixed_width_is_said() {
    let f = fixture().await;
    let header_only = "tipo_documento,numero_documento,nombres\n";
    let uri = "/quality/sources/entregas/files/diario/clientes_solo.csv";
    assert_eq!(
        f.put(LANDER, None, uri, header_only).await.0,
        StatusCode::CREATED
    );
    let detect_uri = "/quality/sources/entregas/layouts/detect";
    let ask = |header: Option<bool>| {
        let mut body = serde_json::json!({ "folder": "diario", "name": "clientes_solo.csv" });
        if let Some(h) = header {
            body["header"] = h.into();
            body["separator"] = ",".into();
        }
        body
    };
    let (status, guess) = f.json(MANAGER, "POST", detect_uri, ask(None)).await;
    assert_eq!(status, StatusCode::OK, "{guess}");
    assert_eq!(guess["layout"]["header"]["value"], true);
    assert_eq!(
        guess["columns"],
        serde_json::json!(["tipo_documento", "numero_documento", "nombres"])
    );
    assert_eq!(guess["notes"], serde_json::json!([]));
    let (_, off) = f.json(MANAGER, "POST", detect_uri, ask(Some(false))).await;
    assert_eq!(off["layout"]["header"]["value"], false);
    assert_eq!(
        off["columns"],
        serde_json::json!(["col_1", "col_2", "col_3"])
    );
    let (_, on) = f.json(MANAGER, "POST", detect_uri, ask(Some(true))).await;
    assert_eq!(on["columns"], guess["columns"]);

    let mut fixed = String::new();
    for i in 1..=20 {
        fixed.push_str(&format!(
            "{i:010}20261101DEBITO  SUCURSAL     {:>12}\n",
            i * 100
        ));
    }
    let uri = "/quality/sources/entregas/files/diario/movs_fijo.txt";
    assert_eq!(f.put(LANDER, None, uri, fixed).await.0, StatusCode::CREATED);
    let body = serde_json::json!({ "folder": "diario", "name": "movs_fijo.txt" });
    let (status, guess) = f.json(MANAGER, "POST", detect_uri, body).await;
    assert_eq!(status, StatusCode::OK, "{guess}");
    assert_eq!(
        guess["notes"],
        serde_json::json!(["no_separator", "fixed_width"])
    );
    assert_eq!(guess["columns"], serde_json::json!(["col_1"]));
    // Read as fixed width, nothing is left to warn about: it is not one column.
    let body =
        serde_json::json!({ "folder": "diario", "name": "movs_fijo.txt", "fixed_width": true });
    let (status, fixed) = f.json(MANAGER, "POST", detect_uri, body).await;
    assert_eq!(status, StatusCode::OK, "{fixed}");
    assert_eq!(fixed["notes"], serde_json::json!([]));
    assert_eq!(fixed["layout"]["format"]["format"], "fixed_width");
}

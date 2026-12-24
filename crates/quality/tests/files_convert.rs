//! A files cut's `convert` step (decision 0114, points 6, 9 and 10) on an
//! ephemeral PostgreSQL, the lake's objects in memory: the series' files
//! picked by the load (snapshot: the newest; incremental: what earlier
//! cuts did not read), each converted once by content and layout (rows and
//! rejects Parquet beside each other), the cut's picks recorded; a file
//! whose column is gone is held out (or stops the cut, as its set says)
//! until accepted as a new version of the format or discarded; nothing
//! arrived fails `file_not_arrived`.
//! Synthetic values only.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use chrono::{NaiveDate, TimeZone, Utc};
use contracts::ModuleRegistry;
use quality::catalog::{Catalog, CatalogSnapshot, DatasetMapping};
use quality::files::{self, Landed};
use quality::files_api::LakeFiles;
use quality::files_convert_run::Converter;
use quality::files_layouts::{self, ToSave};
use quality::module::QualityModule;
use quality_store::module_migrations::PgModuleMigrator;
use sqlx::PgPool;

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

struct Movs(&'static str);
#[async_trait::async_trait]
impl Catalog for Movs {
    async fn snapshot(&self, dataset: &str) -> Result<Option<CatalogSnapshot>, String> {
        Ok((dataset == "movs").then(|| CatalogSnapshot {
            commit: "c1".into(),
            mapping: format!(
                "dataset: movs\nsource: movs\nfrom: {{ source: entregas, table: movs.movs, \
                 window: {{ field: Fecha, days: 30 }}{} }}\nfields:\n  \
                 Documento: {{ column: documento, type: number }}\n  \
                 Valor: {{ column: valor, type: number }}\n  \
                 Fecha: {{ column: fecha, type: date }}\n",
                self.0
            ),
            others: Vec::new(),
            rules: Vec::new(),
        }))
    }
    async fn mappings(&self) -> Result<Vec<DatasetMapping>, String> {
        Ok(Vec::new())
    }
}

/// The bad row every file ends with.
const BAD: &[u8] = b"99;no-es;21/12/2026\r\n";

/// `n` rows, `;`, decimal comma, `dd/mm/yyyy`, then one bad value.
fn csv(n: u32) -> Vec<u8> {
    let mut t = b"documento;valor;fecha\r\n".to_vec();
    for i in 1..=n {
        t.extend_from_slice(format!("{i};{i},5;1{}/12/2026\r\n", i % 9).as_bytes());
    }
    t.extend_from_slice(BAD);
    t
}

/// A file whose `valor` column is gone.
fn without_valor() -> Vec<u8> {
    b"documento;fecha\r\n1;10/12/2026\r\n2;11/12/2026\r\n".to_vec()
}

struct Fixture {
    _db: testkit::TestDb,
    pool: PgPool,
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
    sqlx::query(
        "INSERT INTO quality.sources (name, driver, fields, secrets) \
         VALUES ('entregas', 'files', '{}', 'sealed:{}')",
    )
    .execute(&db.pool)
    .await
    .unwrap();
    let pool = db.pool.clone();
    Fixture {
        _db: db,
        pool,
        lake: Arc::new(Objects::default()),
    }
}

impl Fixture {
    async fn land(&self, name: &str, bytes: Vec<u8>, day: u32) {
        let sha = quality_files_sha(&bytes);
        let at = Utc.with_ymd_and_hms(2026, 12, day, 12, 0, 0).unwrap();
        let key = files::raw_key("entregas", "diario", name, &sha, at);
        self.lake
            .0
            .lock()
            .unwrap()
            .insert(key.clone(), bytes.clone());
        files::record(
            &self.pool,
            &Landed {
                source: "entregas",
                folder: "diario",
                name,
                sha256: &sha,
                size: bytes.len() as u64,
                key: &key,
                landed_by: "lander",
                service_account: None,
                landed_at: at,
            },
        )
        .await
        .unwrap();
    }

    async fn layout(&self, sample: &[u8]) {
        let layout = quality_files::detect(sample).unwrap();
        let mut tx = self.pool.begin().await.unwrap();
        let s = ToSave {
            source: "entregas",
            series: "movs",
            part: "movs",
            folder: "diario",
            pattern: Some("movs_{yyyymmdd}.csv"),
            layout: &layout,
            detected_from: None,
            saved_by: "steward",
        };
        files_layouts::save(&mut tx, &s).await.unwrap();
        tx.commit().await.unwrap();
    }

    fn converter(&self, load: &'static str) -> Converter {
        Converter {
            pool: self.pool.clone(),
            catalog: Arc::new(Movs(load)),
            lake: self.lake.clone(),
            spool: std::env::temp_dir(),
            locations: None,
        }
    }

    /// The cut's extract, accepted (what `loaded` reads).
    /// The cut's extract `run` compiled (its files recorded as that load's,
    /// as the compiler does) and reported done.
    async fn accept(&self, run: &str, cut: NaiveDate) {
        sqlx::query(
            "INSERT INTO quality.cuts (dataset, cut, due_at) VALUES ('movs', $1, now()) \
             ON CONFLICT DO NOTHING",
        )
        .bind(cut)
        .execute(&self.pool)
        .await
        .unwrap();
        quality::files_convert::record_load(&self.pool, ("movs", cut, run))
            .await
            .unwrap();
        for sql in [
            "INSERT INTO quality.job_bundles (run, kind, dataset, cut, digest, bundle, asked_by) \
             VALUES ($1, 'extract', 'movs', $2, 'd', 'b', 't')",
            "INSERT INTO quality.job_reports (run, state, report, reported_by) \
             SELECT $1, 'done', '{}', 't' WHERE $2::date IS NOT NULL",
        ] {
            sqlx::query(sql)
                .bind(run)
                .bind(cut)
                .execute(&self.pool)
                .await
                .unwrap();
        }
    }

    async fn picks(&self, cut: NaiveDate) -> Vec<(String, bool)> {
        sqlx::query_as(
            "SELECT name, rejects_key IS NOT NULL FROM quality.file_picks \
              WHERE dataset = 'movs' AND cut = $1 ORDER BY name",
        )
        .bind(cut)
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }
}

fn quality_files_sha(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Holds `quality:ViewPipelines` on `pipeline/movs` only, when `sees`.
struct Sees(bool);
impl contracts::Access for Sees {
    fn can(&self, action: &str, resource: &str) -> bool {
        self.0 && action == "quality:ViewPipelines" && resource == "pipeline/movs"
    }
    fn can_some(&self, action: &str) -> bool {
        self.0 && action == "quality:ViewPipelines"
    }
}

struct NoAudit;
#[async_trait::async_trait]
impl contracts::AuditTrail for NoAudit {
    async fn record(&self, _: &contracts::Caller, _: &contracts::AuditEntry) -> Result<(), String> {
        Ok(())
    }
}

/// `GET …/cuts/{cut}/files` as a caller who sees the pipeline, or not.
async fn cut_files(pool: &PgPool, cut: &str, sees: bool) -> (u16, serde_json::Value) {
    use tower::ServiceExt;
    let caller = contracts::Caller::new(
        "00000000-0000-0000-0000-0000000000a1".into(),
        None,
        "192.0.2.1".into(),
        None,
        Arc::new(Sees(sees)),
        Arc::new(NoAudit),
    );
    let req = axum::http::Request::builder()
        .uri(format!("/quality/datasets/movs/cuts/{cut}/files"))
        .body(axum::body::Body::empty())
        .unwrap();
    let res = quality::files_cut_api::routes(pool.clone())
        .layer(axum::Extension(caller))
        .oneshot(req)
        .await
        .unwrap();
    let status = res.status().as_u16();
    let bytes = axum::body::to_bytes(res.into_body(), usize::MAX)
        .await
        .unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or_default())
}

fn day(d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 12, d).unwrap()
}

#[tokio::test]
#[allow(clippy::too_many_lines)] // one story: three cuts and their files
async fn an_incremental_cut_converts_the_new_files_once_with_their_rejects() {
    let f = fixture().await;
    let first = csv(20);
    f.layout(&first[..first.len() - BAD.len()]).await;
    f.land("movs_20261218.csv", first, 18).await;
    let conv = f.converter(", load: { strategy: incremental }");

    let counts = conv.run("run-1", "movs", day(19)).await.unwrap();
    assert_eq!(counts["files"], 1);
    assert_eq!(
        (counts["read"], counts["loaded"], counts["rejected"]),
        (21, 20, 1)
    );
    assert_eq!(f.picks(day(19)).await, [("movs_20261218.csv".into(), true)]);
    let objects: Vec<String> = f.lake.0.lock().unwrap().keys().cloned().collect();
    assert!(objects.iter().any(|k| k.contains("/conv/movs/movs/")));
    assert!(objects.iter().any(|k| k.contains("/rejects/movs/movs/")));

    // Who sees the pipeline sees the file and its rejects by reason.
    let (status, files) = cut_files(&f.pool, "2026-12-19", true).await;
    assert_eq!(status, 200);
    assert_eq!(files[0]["name"], "movs_20261218.csv");
    assert_eq!(
        (files[0]["loaded"].as_u64(), files[0]["rejected"].as_u64()),
        (Some(20), Some(1))
    );
    assert_eq!(files[0]["reasons"][0]["column"], "valor");
    assert_eq!(files[0]["reasons"][0]["reason"], "value_not_decimal");
    assert_eq!(cut_files(&f.pool, "2026-12-19", false).await.0, 403);
    assert_eq!(cut_files(&f.pool, "ayer", true).await.0, 422);

    // Run again: the same pick, the conversion not made twice.
    let n = f.lake.0.lock().unwrap().len();
    conv.run("run-1b", "movs", day(19)).await.unwrap();
    assert_eq!(f.lake.0.lock().unwrap().len(), n);
    let conversions: i64 = sqlx::query_scalar("SELECT count(*) FROM quality.file_conversions")
        .fetch_one(&f.pool)
        .await
        .unwrap();
    assert_eq!(conversions, 1);

    // The next cut reads only the file that came after.
    f.accept("extract-19", day(19)).await;
    f.land("movs_20261219.csv", csv(5), 19).await;
    let counts = conv.run("run-2", "movs", day(20)).await.unwrap();
    assert_eq!((counts["files"], counts["loaded"]), (1, 5));
    assert_eq!(f.picks(day(20)).await, [("movs_20261219.csv".into(), true)]);

    // A file whose column is gone is held out (decision 0114, amendment
    // of 2026-12-24): the cut goes on, the file listed with what changed.
    f.accept("extract-20", day(20)).await;
    f.land("movs_20261220.csv", without_valor(), 20).await;
    let counts = conv.run("run-3", "movs", day(21)).await.unwrap();
    assert_eq!((counts["files"], counts["held"]), (0, 1));
    let (_, files) = cut_files(&f.pool, "2026-12-21", true).await;
    assert_eq!(files[0]["name"], "movs_20261220.csv");
    assert_eq!(files[0]["held"]["code"], "source_column_gone");
    assert_eq!(files[0]["held"]["columns"][0], "valor");
    assert_eq!(files[0]["converted"], false);

    // A set that stops on a change fails the cut, and the cut names it.
    quality::files_sets_ops::on_change(&f.pool, ("entregas", "movs", "movs"), "stop")
        .await
        .unwrap();
    let failed = conv.run("run-3b", "movs", day(21)).await.unwrap_err();
    assert_eq!(failed.class, "file_structure_changed");
    assert_eq!(
        failed.message,
        "file movs_20261220.csv: source_column_gone: valor"
    );
    sqlx::query(
        "INSERT INTO quality.cuts (dataset, cut, due_at) VALUES ('movs', $1, now()) \
         ON CONFLICT DO NOTHING",
    )
    .bind(day(21))
    .execute(&f.pool)
    .await
    .unwrap();
    let (step, class): (Option<String>, Option<String>) = sqlx::query_as(
        "UPDATE quality.cuts SET state = 'failed' WHERE dataset = 'movs' AND cut = $1 \
         RETURNING failed_step, failed_class",
    )
    .bind(day(21))
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(step.as_deref(), Some("convert"));
    assert_eq!(class.as_deref(), Some("file_structure_changed"));

    // Accepted: a second version of the format reads it (its `valor`
    // empty); the files before keep the first.
    let at = ("entregas", "movs", "movs");
    let a = quality::files_sets_ops::accept(
        &f.pool,
        f.lake.as_ref(),
        at,
        "movs_20261220.csv",
        "steward",
    )
    .await
    .unwrap();
    assert_eq!((a.version, a.new_version), (2, true));
    let counts = conv.run("run-3c", "movs", day(21)).await.unwrap();
    assert_eq!(
        (counts["files"], counts["loaded"], counts["held"]),
        (1, 2, 0)
    );
    let set = quality::files_sets::set(&f.pool, "entregas", "movs", "movs")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(set.table.names(), ["documento", "valor", "fecha"]);
    assert_eq!(set.versions[0].1.names(), ["documento", "fecha"]);

    // Another changed file, discarded: never read, nothing held.
    f.accept("extract-21", day(21)).await;
    f.land("movs_20261221.csv", b"a,b\n1,2\n".to_vec(), 21)
        .await;
    let failed = conv.run("run-4", "movs", day(22)).await.unwrap_err();
    assert_eq!(failed.class, "file_structure_changed");
    quality::files_sets_ops::discard(&f.pool, at, "movs_20261221.csv", "steward")
        .await
        .unwrap();
    let counts = conv.run("run-4b", "movs", day(22)).await.unwrap();
    assert_eq!((counts["files"], counts["held"]), (0, 0));
}

#[tokio::test]
async fn a_snapshot_reads_the_newest_file_and_fails_when_none_arrived() {
    let f = fixture().await;
    let first = csv(4);
    f.layout(&first[..first.len() - BAD.len()]).await;
    let conv = f.converter("");
    // The cut's chain converts before it extracts, on the converter.
    let snapshot = Movs("").snapshot("movs").await.unwrap().unwrap();
    let mapping = quality::mapping::Mapping::parse(&snapshot.mapping).unwrap();
    let mut steps = quality::schedules_api::cut_steps("movs", "2026-12-19", &mapping, false);
    quality::schedules_api::before_extract(&f.pool, &mapping, &mut steps)
        .await
        .unwrap();
    let kinds: Vec<(&str, Option<&str>)> = steps
        .iter()
        .map(|s| (s.kind.as_str(), s.engine.as_deref()))
        .collect();
    assert_eq!(
        kinds,
        [
            ("prepare", None),
            ("convert", Some("files")),
            ("extract", None),
            ("derive", None),
            ("evaluate", None)
        ]
    );
    assert_eq!(steps[1].parameters, steps[2].parameters);
    let none = conv.run("run-0", "movs", day(19)).await.unwrap_err();
    assert_eq!(none.class, "file_not_arrived");
    f.land("movs_20261217.csv", first, 17).await;
    f.land("movs_20261218.csv", csv(7), 18).await;
    let counts = conv.run("run-1", "movs", day(19)).await.unwrap();
    assert_eq!((counts["files"], counts["loaded"]), (1, 7));
    assert_eq!(f.picks(day(19)).await, [("movs_20261218.csv".into(), true)]);
    let reported: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT r.state, r.error_class FROM quality.job_reports r \
           JOIN quality.job_bundles b ON b.run = r.run WHERE b.kind = 'convert' \
          ORDER BY r.received_at",
    )
    .fetch_all(&f.pool)
    .await
    .unwrap();
    assert_eq!(
        reported,
        [
            ("failed".into(), Some("file_not_arrived".into())),
            ("done".into(), None)
        ]
    );
}

/// A file replaced with the content another file holds (decision 0114,
/// ruling 11: a file is its name): the replacement is picked, converted
/// under its own name (its rows' `_file` name it) and recorded as that
/// name's load; two names with one content in one cut are both loaded.
#[tokio::test]
async fn a_file_replaced_with_another_file_s_content_is_loaded_under_its_name() {
    let f = fixture().await;
    let first = csv(3);
    f.layout(&first[..first.len() - BAD.len()]).await;
    let conv = f.converter(", load: { strategy: incremental }");
    f.land("movs_20261217.csv", csv(3), 17).await;
    f.land("movs_20261218.csv", csv(6), 18).await;
    conv.run("run-1", "movs", day(19)).await.unwrap();
    f.accept("extract-19", day(19)).await;

    // movs_20261217.csv replaced with movs_20261218.csv's content.
    f.land("movs_20261217.csv", csv(6), 19).await;
    let counts = conv.run("run-2", "movs", day(20)).await.unwrap();
    assert_eq!((counts["files"], counts["loaded"]), (1, 6));
    assert_eq!(f.picks(day(20)).await, [("movs_20261217.csv".into(), true)]);
    f.accept("extract-20", day(20)).await;
    let keys: Vec<(String, String)> = sqlx::query_as(
        "SELECT name, key FROM quality.file_conversions WHERE sha256 = $1 ORDER BY name",
    )
    .bind(quality_files_sha(&csv(6)))
    .fetch_all(&f.pool)
    .await
    .unwrap();
    assert_eq!(keys.len(), 2, "one conversion per name: {keys:?}");
    assert_ne!(keys[0].1, keys[1].1);
    let reads = quality::files_convert::reads(&f.pool, "movs", day(20))
        .await
        .unwrap();
    let read: Vec<(&str, &str)> = reads
        .iter()
        .map(|r| (r.name.as_str(), r.load.as_str()))
        .collect();
    assert_eq!(
        read,
        [
            ("movs_20261218.csv", "extract-19"),
            ("movs_20261217.csv", "extract-20")
        ]
    );

    // Two names landed with one content: both picked and loaded.
    f.land("movs_20261220.csv", csv(2), 20).await;
    f.land("movs_20261221.csv", csv(2), 20).await;
    let counts = conv.run("run-3", "movs", day(21)).await.unwrap();
    assert_eq!((counts["files"], counts["loaded"]), (2, 4));
    f.accept("extract-21", day(21)).await;
    let loads: i64 =
        sqlx::query_scalar("SELECT count(*) FROM quality.file_loads WHERE load = 'extract-21'")
            .fetch_one(&f.pool)
            .await
            .unwrap();
    assert_eq!(loads, 2);
}

/// A workbook's sheet is a part (decision 0114, Phase 2): its rows load
/// as a text file's do, with its sheet and rows as provenance; a later
/// workbook without that sheet fails the cut `sheet_gone`.
#[tokio::test]
async fn a_workbook_sheet_converts_and_a_missing_sheet_fails_typed() {
    let f = fixture().await;
    let xlsx = include_bytes!("../../quality-files/tests/fixtures/libro.xlsx").to_vec();
    let sheet = quality_files::sheet::read(&xlsx, "reporte")
        .unwrap()
        .unwrap();
    let layout = quality_files::sheet::detect(&sheet, Default::default()).unwrap();
    let mut tx = f.pool.begin().await.unwrap();
    let s = ToSave {
        source: "entregas",
        series: "movs",
        part: "movs",
        folder: "diario",
        pattern: Some("movs_{yyyymmdd}.csv"),
        layout: &layout,
        detected_from: None,
        saved_by: "steward",
    };
    files_layouts::save(&mut tx, &s).await.unwrap();
    tx.commit().await.unwrap();
    let conv = f.converter("");
    f.land("movs_20261218.csv", xlsx, 18).await;
    let counts = conv.run("run-1", "movs", day(19)).await.unwrap();
    assert_eq!((counts["files"], counts["loaded"]), (1, 2), "{counts:?}");
    // A workbook without the sheet, then a text file: each held out
    // (`sheet_gone`, `file_unreadable`), the snapshot reading the newest
    // file that is still the set's format.
    let ods = include_bytes!("../../quality-files/tests/fixtures/libro.ods").to_vec();
    f.land("movs_20261219.csv", ods, 19).await;
    let counts = conv.run("run-2", "movs", day(20)).await.unwrap();
    assert_eq!(
        (counts["files"], counts["loaded"], counts["held"]),
        (1, 2, 1)
    );
    f.land("movs_20261220.csv", csv(3), 20).await;
    conv.run("run-3", "movs", day(21)).await.unwrap();
    let held: Vec<(String, String)> = sqlx::query_as(
        "SELECT name, held->>'code' FROM quality.file_picks \
          WHERE cut = $1 AND held IS NOT NULL ORDER BY name",
    )
    .bind(day(21))
    .fetch_all(&f.pool)
    .await
    .unwrap();
    assert_eq!(
        held,
        [
            ("movs_20261219.csv".into(), "sheet_gone".into()),
            ("movs_20261220.csv".into(), "file_unreadable".into())
        ]
    );
}

//! A files source over a bucket (decision 0114, amendment of 2026-12-22)
//! on an ephemeral PostgreSQL, the bucket and the lake in memory: each
//! cut lists the prefix (new, changed, gone, back by ETag, size and time),
//! a lake bucket not marked as a data bucket makes the cut wait, a file
//! gone from the bucket keeps its loaded rows (incremental) and a snapshot
//! whose newest file went before it was ever read fails `file_gone`.
//! Synthetic values only.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use chrono::NaiveDate;
use contracts::ModuleRegistry;
use quality::catalog::{Catalog, CatalogSnapshot, DatasetMapping};
use quality::files_api::{LakeFiles, ObjectPage};
use quality::files_convert_run::Converter;
use quality::files_layouts::{self, ToSave};
use quality::files_location::{LocationFailure, Locations, Opened, Probe};
use quality::module::QualityModule;
use quality::source::Source;
use quality_files::location::{Listed, Location, LOCATION_FOLDER};
use quality_store::module_migrations::PgModuleMigrator;
use sqlx::PgPool;

const PREFIX: &str = "entregas/";

/// The lake's own objects (conversions).
#[derive(Default)]
struct Lake(Mutex<BTreeMap<String, Vec<u8>>>);

#[async_trait::async_trait]
impl LakeFiles for Lake {
    async fn put_file(&self, key: &str, path: &Path, _: u64, _: &str) -> Result<bool, String> {
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        Ok(self.0.lock().unwrap().insert(key.into(), bytes).is_none())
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

/// An object's bytes, ETag and time.
type Object = (Vec<u8>, String, String);

/// A foreign bucket: objects with their ETag and time; never written.
#[derive(Default)]
struct Bucket {
    objects: Mutex<BTreeMap<String, Object>>,
    clock: AtomicU32,
    gets: AtomicU32,
}

impl Bucket {
    fn put(&self, name: &str, bytes: Vec<u8>) {
        let tick = self.clock.fetch_add(1, Ordering::SeqCst);
        let etag = format!("\"{}\"", &sha(&bytes)[..16]);
        let at = format!("2026-12-22T10:{:02}:00Z", tick % 60);
        self.objects
            .lock()
            .unwrap()
            .insert(format!("{PREFIX}{name}"), (bytes, etag, at));
    }
    fn remove(&self, name: &str) {
        self.objects
            .lock()
            .unwrap()
            .remove(&format!("{PREFIX}{name}"));
    }
}

#[async_trait::async_trait]
impl LakeFiles for Bucket {
    async fn put_file(&self, _: &str, _: &Path, _: u64, _: &str) -> Result<bool, String> {
        panic!("a foreign bucket is never written");
    }
    async fn head_bytes(&self, key: &str, len: u64) -> Result<Option<Vec<u8>>, String> {
        let held = self.objects.lock().unwrap();
        Ok(held
            .get(key)
            .map(|(b, ..)| b[..b.len().min(len as usize)].to_vec()))
    }
    async fn get_file(&self, key: &str, path: &Path) -> Result<bool, String> {
        self.gets.fetch_add(1, Ordering::SeqCst);
        let held = self.objects.lock().unwrap();
        match held.get(key) {
            Some((b, ..)) => std::fs::write(path, b)
                .map(|()| true)
                .map_err(|e| e.to_string()),
            None => Ok(false),
        }
    }
    async fn list_objects(&self, prefix: &str, _: Option<&str>) -> Result<ObjectPage, String> {
        let held = self.objects.lock().unwrap();
        let mut page = ObjectPage::default();
        for (key, (bytes, etag, at)) in held.iter() {
            let Some(rest) = key.strip_prefix(prefix) else {
                continue;
            };
            match rest.split_once('/') {
                Some((dir, _)) => {
                    let f = format!("{prefix}{dir}/");
                    if !page.folders.contains(&f) {
                        page.folders.push(f);
                    }
                }
                None => page.objects.push(Listed {
                    key: key.clone(),
                    size: bytes.len() as u64,
                    etag: etag.clone(),
                    modified: at.clone(),
                }),
            }
        }
        Ok(page)
    }
}

/// The core's side: the bucket a data bucket once `marked`.
struct Places {
    bucket: Arc<Bucket>,
    marked: AtomicBool,
    /// What the lake was told of its file events.
    told: Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl Locations for Places {
    async fn open(&self, _: &str) -> Result<Opened, LocationFailure> {
        Ok(Opened::At {
            location: Location::Lake {
                bucket: "files".into(),
                prefix: PREFIX.into(),
            },
            files: self.bucket.clone(),
        })
    }
    async fn test(&self, _: &Source) -> Result<Probe, LocationFailure> {
        Ok(Probe::default())
    }
    async fn claim(&self, _: &str, bucket: &str, _: &str) -> Result<(), LocationFailure> {
        if bucket == "files" && self.marked.load(Ordering::SeqCst) {
            Ok(())
        } else {
            Err(LocationFailure::NotADataBucket)
        }
    }
    async fn release(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
    async fn data_buckets(&self) -> Result<Vec<String>, LocationFailure> {
        Ok(vec!["files".into()])
    }
    async fn events_target(&self, path: &str, token: &str) -> Result<String, String> {
        self.told
            .lock()
            .unwrap()
            .push(format!("target {path} {}", token.len()));
        Ok("online".into())
    }
    async fn events_bucket(&self, bucket: &str, prefixes: &[String]) -> Result<(), String> {
        self.told
            .lock()
            .unwrap()
            .push(format!("{bucket} {}", prefixes.join(",")));
        Ok(())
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
        let snapshot = self.snapshot("movs").await?.expect("movs");
        Ok(vec![DatasetMapping {
            dataset: "movs".into(),
            yaml: snapshot.mapping,
        }])
    }
}

/// `n` rows, `;`, decimal comma, `dd/mm/yyyy`.
fn csv(n: u32) -> Vec<u8> {
    let mut t = b"documento;valor;fecha\r\n".to_vec();
    for i in 1..=n {
        t.extend_from_slice(format!("{i};{i},5;1{}/12/2026\r\n", i % 9).as_bytes());
    }
    t
}

fn sha(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn day(d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 12, d).unwrap()
}

struct Fixture {
    _db: testkit::TestDb,
    pool: PgPool,
    bucket: Arc<Bucket>,
    places: Arc<Places>,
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
         VALUES ('entregas', 'files', \
                 '{\"location\":\"lake\",\"bucket\":\"files\",\"prefix\":\"entregas\"}', \
                 'sealed:{}')",
    )
    .execute(&db.pool)
    .await
    .unwrap();
    let sample = csv(4);
    let layout = quality_files::detect(&sample).unwrap();
    let mut tx = db.pool.begin().await.unwrap();
    files_layouts::save(
        &mut tx,
        &ToSave {
            source: "entregas",
            series: "movs",
            part: "movs",
            folder: LOCATION_FOLDER,
            pattern: Some("movs_{yyyymmdd}.csv"),
            layout: &layout,
            detected_from: None,
            saved_by: "steward",
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let bucket = Arc::new(Bucket::default());
    let places = Arc::new(Places {
        bucket: bucket.clone(),
        marked: AtomicBool::new(true),
        told: Mutex::new(Vec::new()),
    });
    let pool = db.pool.clone();
    Fixture {
        _db: db,
        pool,
        bucket,
        places,
    }
}

impl Fixture {
    fn converter(&self, load: &'static str) -> Converter {
        Converter {
            pool: self.pool.clone(),
            catalog: Arc::new(Movs(load)),
            lake: Arc::new(Lake::default()),
            spool: std::env::temp_dir(),
            locations: Some(self.places.clone()),
        }
    }

    /// The cut's extract `run` recorded as that cut's load and done.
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

    async fn picks(&self, cut: NaiveDate) -> Vec<String> {
        sqlx::query_scalar(
            "SELECT name FROM quality.file_picks WHERE dataset = 'movs' AND cut = $1 ORDER BY name",
        )
        .bind(cut)
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }

    /// The newest listing's counts.
    async fn listed(&self) -> serde_json::Value {
        quality::files_location::last_listing(&self.pool, "entregas")
            .await
            .unwrap()
            .expect("a listing")
            .counts
    }

    /// The bucket listed from the files dialog.
    async fn list(&self) -> quality::files_location::Listing {
        quality::files_location::refresh(
            &self.pool,
            "entregas",
            &Location::Lake {
                bucket: "files".into(),
                prefix: PREFIX.into(),
            },
            self.bucket.as_ref(),
            (None, Some("steward")),
        )
        .await
        .unwrap()
    }

    async fn states(&self) -> Vec<(String, String, String)> {
        sqlx::query_as(
            "SELECT name, state, origin FROM quality.source_files \
              WHERE source = 'entregas' AND state <> 'replaced' ORDER BY name",
        )
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }
}

async fn l_skipped(f: &Fixture) -> Vec<(String, String)> {
    quality::files_location::last_listing(&f.pool, "entregas")
        .await
        .unwrap()
        .expect("a listing")
        .skipped
        .into_iter()
        .map(|s| (s.name, s.reason))
        .collect()
}

fn n(v: &serde_json::Value, k: &str) -> u64 {
    v[k].as_u64().unwrap_or(u64::MAX)
}

#[tokio::test]
async fn each_cut_lists_the_bucket_and_a_gone_file_keeps_its_rows() {
    let f = fixture().await;
    let conv = f.converter(", load: { strategy: incremental }");
    f.bucket.put("movs_20261218.csv", csv(20));
    f.bucket
        .put("léame.txt", b"no es un archivo de datos".to_vec());
    f.bucket.put(".oculto", b"x".to_vec());
    f.bucket.put("viejos/movs_20261101.csv", csv(2));
    f.bucket.put("viejos/m.parquet", b"PAR1".to_vec());
    f.bucket.put("1/2/3/4/5/6/hondo.csv", csv(1));

    // Not a data bucket yet: the cut waits, it does not fail on the data.
    f.places.marked.store(false, Ordering::SeqCst);
    let waits = conv.run("run-0", "movs", day(19)).await.unwrap_err();
    assert_eq!(waits.class, "waits_for_data_bucket");
    assert!(quality::files_location::waiting("entregas"));
    f.places.marked.store(true, Ordering::SeqCst);

    let counts = conv.run("run-1", "movs", day(19)).await.unwrap();
    assert!(!quality::files_location::waiting("entregas"));
    assert_eq!((counts["files"], counts["loaded"]), (1, 20));
    assert_eq!(f.picks(day(19)).await, ["movs_20261218.csv"]);
    let l = f.listed().await;
    // Every file is known, sub-folders' too (their names carry the
    // folder; the series' pattern names none, so it does not pick them);
    // what is not read is named with why.
    assert_eq!(
        (n(&l, "new"), n(&l, "folders"), n(&l, "skipped")),
        (3, 6, 3),
        "{l}"
    );
    assert_eq!(
        l_skipped(&f).await,
        [
            (".oculto".to_string(), "name".to_string()),
            ("viejos/m.parquet".into(), "format".into()),
            ("1/2/3/4/5/6/".into(), "depth".into()),
        ]
    );
    assert!(f
        .states()
        .await
        .iter()
        .any(|(n, _, _)| n == "viejos/movs_20261101.csv"));
    f.accept("extract-19", day(19)).await;

    // Listed again with nothing changed: nothing read again.
    let gets = f.bucket.gets.load(Ordering::SeqCst);
    let again = f.list().await;
    assert_eq!((again.new, again.changed, again.unchanged), (0, 0, 3));
    assert_eq!(f.bucket.gets.load(Ordering::SeqCst), gets);

    // A new file and a changed one: both read whole.
    f.bucket.put("movs_20261219.csv", csv(5));
    f.bucket.put("movs_20261218.csv", csv(3));
    let counts = conv.run("run-2", "movs", day(20)).await.unwrap();
    assert_eq!((counts["files"], counts["loaded"]), (2, 8));
    let l = f.listed().await;
    assert_eq!((n(&l, "new"), n(&l, "changed")), (1, 1), "{l}");
    f.accept("extract-20", day(20)).await;

    // A file expired by the bucket: recorded gone, its rows still read.
    f.bucket.remove("movs_20261218.csv");
    f.bucket.put("movs_20261220.csv", csv(4));
    let counts = conv.run("run-3", "movs", day(21)).await.unwrap();
    assert_eq!((counts["files"], counts["loaded"]), (1, 4));
    let l = f.listed().await;
    assert_eq!(n(&l, "gone"), 1, "{l}");
    assert_eq!(l["gone_names"], serde_json::json!(["movs_20261218.csv"]));
    f.accept("extract-21", day(21)).await;
    let reads = quality::files_convert::reads(&f.pool, "movs", day(21))
        .await
        .unwrap();
    let mut read: Vec<&str> = reads.iter().map(|r| r.name.as_str()).collect();
    read.sort_unstable();
    assert_eq!(
        read,
        [
            "movs_20261218.csv",
            "movs_20261219.csv",
            "movs_20261220.csv"
        ]
    );
    let states = f.states().await;
    assert!(states.contains(&("movs_20261218.csv".into(), "gone".into(), "listed".into())));

    // Back in the bucket as it was: back, not new.
    f.bucket.put("movs_20261218.csv", csv(3));
    let back = f.list().await;
    assert_eq!((back.back, back.new), (1, 0), "{back:?}");
}

#[tokio::test]
async fn a_snapshot_keeps_its_read_file_and_fails_when_the_newest_went_unread() {
    let f = fixture().await;
    let conv = f.converter("");
    f.bucket.put("movs_20261217.csv", csv(4));
    f.bucket.put("movs_20261218.csv", csv(7));
    f.list().await;
    let counts = conv.run("run-1", "movs", day(19)).await.unwrap();
    assert_eq!((counts["files"], counts["loaded"]), (1, 7));
    assert_eq!(f.picks(day(19)).await, ["movs_20261218.csv"]);

    // The newest file expired after it was read: still the snapshot.
    f.bucket.remove("movs_20261218.csv");
    let counts = conv.run("run-2", "movs", day(20)).await.unwrap();
    assert_eq!((counts["files"], counts["loaded"]), (1, 7));
    assert_eq!(f.picks(day(20)).await, ["movs_20261218.csv"]);

    // A newer file listed, then gone before any cut read it.
    f.bucket.put("movs_20261219.csv", csv(2));
    f.list().await;
    f.bucket.remove("movs_20261219.csv");
    let failed = conv.run("run-3", "movs", day(21)).await.unwrap_err();
    assert_eq!(failed.class, "file_gone", "{}", failed.message);
}

/// An event's body as the lake posts it (synthetic).
fn event(name: &str, kind: &str, seq: &str) -> serde_json::Value {
    let key = format!("{PREFIX}{name}").replace('/', "%2F");
    serde_json::json!({ "Records": [{ "eventName": kind,
        "s3": { "bucket": { "name": "files" },
                "object": { "key": key, "eTag": "e", "sequencer": seq } } }] })
}

#[tokio::test]
async fn the_lakes_events_record_check_and_cut_a_file_as_it_arrives() {
    let f = fixture().await;
    let worker = quality::files_events::Worker {
        pool: f.pool.clone(),
        locations: f.places.clone(),
        catalog: Some(Arc::new(Movs(""))),
    };
    // The lake is told once of the source's prefix, the target first.
    let at = ("/internal/quality/v1/file-events", "t0k3n-0123456789abcdef");
    quality::files_events_subs::subscribe_all(&f.pool, f.places.as_ref(), at)
        .await
        .unwrap();
    quality::files_events_subs::subscribe_all(&f.pool, f.places.as_ref(), at)
        .await
        .unwrap();
    assert_eq!(
        *f.places.told.lock().unwrap(),
        [
            "target /internal/quality/v1/file-events 22".to_string(),
            "files entregas/".to_string()
        ]
    );
    // A schedule's fire waits while no file of the set came.
    let waits =
        || quality::files_events_subs::waits_for_file(&f.pool, "entregas", "movs.movs", "movs");
    assert!(waits().await.unwrap());
    // Arrived, delivered twice: one event, the file recorded and matched.
    sqlx::query(
        "UPDATE quality.source_file_layouts SET on_arrival = 'arrival' WHERE source = 'entregas'",
    )
    .execute(&f.pool)
    .await
    .unwrap();
    f.bucket.put("movs_20261222.csv", csv(3));
    let body = event("movs_20261222.csv", "s3:ObjectCreated:Put", "1");
    let events = quality::files_events::parse(&body);
    assert_eq!(
        quality::files_events::receive(&f.pool, &events)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        quality::files_events::receive(&f.pool, &events)
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        quality::files_events::handle_pending(&worker)
            .await
            .unwrap(),
        1
    );
    let seen: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT state, seen_by FROM quality.source_files WHERE name = 'movs_20261222.csv'",
    )
    .fetch_all(&f.pool)
    .await
    .unwrap();
    assert_eq!(seen, [("current".to_string(), Some("event".to_string()))]);
    let verdict: String = sqlx::query_scalar(
        "SELECT state FROM quality.file_checks WHERE name = 'movs_20261222.csv'",
    )
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(verdict, "matches");
    assert_eq!(
        f.bucket.gets.load(Ordering::SeqCst),
        0,
        "only its head is read"
    );
    assert!(!waits().await.unwrap());
    // Its set is cut on arrival: queued, opened once due.
    let queued: i64 =
        sqlx::query_scalar("SELECT count(*) FROM quality.file_arrival_cuts WHERE dataset = 'movs'")
            .fetch_one(&f.pool)
            .await
            .unwrap();
    assert_eq!(queued, 1);
    sqlx::query("UPDATE quality.file_arrival_cuts SET due_at = now()")
        .execute(&f.pool)
        .await
        .unwrap();
    quality::files_events_subs::open_due(&f.pool).await.unwrap();
    let cuts: i64 = sqlx::query_scalar("SELECT count(*) FROM quality.cuts WHERE dataset = 'movs'")
        .fetch_one(&f.pool)
        .await
        .unwrap();
    assert_eq!(cuts, 1);
    removals(&f, &worker).await;
}

/// Removals: one the bucket does not confirm changes nothing; once gone,
/// the file is gone; an event of a key no source reads is left.
async fn removals(f: &Fixture, worker: &quality::files_events::Worker) {
    // A removal the bucket does not confirm changes nothing; once gone,
    // the file is gone.
    let removed = event("movs_20261222.csv", "s3:ObjectRemoved:Delete", "2");
    quality::files_events::receive(&f.pool, &quality::files_events::parse(&removed))
        .await
        .unwrap();
    quality::files_events::handle_pending(worker).await.unwrap();
    assert_eq!(f.states().await[0].1, "current");
    f.bucket.remove("movs_20261222.csv");
    let removed = event("movs_20261222.csv", "s3:ObjectRemoved:Delete", "3");
    quality::files_events::receive(&f.pool, &quality::files_events::parse(&removed))
        .await
        .unwrap();
    quality::files_events::handle_pending(worker).await.unwrap();
    assert_eq!(f.states().await[0].1, "gone");
    // An event of a key no source reads.
    let other = serde_json::json!({ "Records": [{ "eventName": "s3:ObjectCreated:Put",
        "s3": { "bucket": { "name": "otro" }, "object": { "key": "x.csv", "eTag": "e" } } }] });
    quality::files_events::receive(&f.pool, &quality::files_events::parse(&other))
        .await
        .unwrap();
    quality::files_events::handle_pending(worker).await.unwrap();
    let outcome: String =
        sqlx::query_scalar("SELECT outcome FROM quality.file_events WHERE bucket = 'otro'")
            .fetch_one(&f.pool)
            .await
            .unwrap();
    assert_eq!(outcome, "no_source");
}

#[tokio::test]
async fn a_changed_file_is_logged_once_however_often_it_is_judged() {
    let f = fixture().await;
    f.bucket
        .put("movs_20261223.csv", b"otra;cosa\r\n1;2\r\n".to_vec());
    f.list().await;
    let store = f.bucket.clone();
    let first = quality::files_sets::check_pending(&f.pool, "entregas", store.as_ref(), None, 10)
        .await
        .unwrap();
    assert_eq!(first.changed, 1);
    // Judged again (its checks dropped, as a new version does).
    sqlx::query("DELETE FROM quality.file_checks")
        .execute(&f.pool)
        .await
        .unwrap();
    quality::files_sets::check_pending(&f.pool, "entregas", store.as_ref(), None, 10)
        .await
        .unwrap();
    let logged: i64 = sqlx::query_scalar("SELECT count(*) FROM quality.file_changes_logged")
        .fetch_one(&f.pool)
        .await
        .unwrap();
    assert_eq!(logged, 1);
}

#[tokio::test]
async fn a_source_not_listed_for_a_day_is_listed_and_its_files_checked() {
    let f = fixture().await;
    f.bucket.put("movs_20261223.csv", csv(3));
    assert_eq!(
        quality::files_reconcile::due(&f.pool).await.unwrap(),
        ["entregas"]
    );
    let mut passed = quality::files_reconcile::Passed::new();
    let listed = quality::files_reconcile::list_next(&f.pool, f.places.as_ref(), &mut passed)
        .await
        .unwrap();
    assert_eq!(listed.as_deref(), Some("entregas"));
    let checked: i64 = sqlx::query_scalar("SELECT count(*) FROM quality.file_checks")
        .fetch_one(&f.pool)
        .await
        .unwrap();
    assert_eq!(checked, 1);
    // Listed: not due again before a day has gone.
    assert!(quality::files_reconcile::due(&f.pool)
        .await
        .unwrap()
        .is_empty());
    sqlx::query("UPDATE quality.source_listings SET listed_at = now() - interval '25 hours'")
        .execute(&f.pool)
        .await
        .unwrap();
    assert_eq!(
        quality::files_reconcile::due(&f.pool).await.unwrap(),
        ["entregas"]
    );
}

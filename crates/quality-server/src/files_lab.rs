//! The files source end to end against a real lake and engine (decision
//! 0114): RustFS and Trino from a lab (`FSE2E_DIR`: its `secrets/root.env`
//! and the addresses `FSE2E_S3`, `FSE2E_TRINO`), PostgreSQL ephemeral.
//! Landed files are converted by the module's converter, then the bundles
//! the compiler writes for the catalog, prepare, extract and derive are run
//! statement by statement as the job runner would (placeholders filled,
//! `only_if_rows` honoured; gold's run counts left out: no gold here).
//! A second run (`files_lab_rows`, the user's ruling of 2026-12-21) checks
//! what cuts read across their loads, by file: rows whose dates have
//! nothing to do with the files' names, a late file, a replaced file, a
//! reload, a keyed mapping, against `quality_files::rows_read`.
//! Synthetic data only. `cargo test -p quality-server files_lab -- --ignored`.

use std::collections::BTreeMap;
use std::sync::Arc;

use chrono::{NaiveDate, TimeZone, Utc};
use quality::bundle::Bundle;
use quality::catalog::{Catalog, CatalogSnapshot, DatasetMapping};
use quality::files::{self, Landed};
use quality::files_api::LakeFiles;
use quality::files_convert::Failed;
use quality::files_convert_run::{Converter, Counts};
use quality::files_layouts::{self, ToSave};
use quality::mapping::Mapping;
use quality_jobs::{FilesExtractInput, Job};
use quality_rules_trino::{TablePath, PROVENANCE_COLUMNS};
use serde_json::Value;

use crate::lake_files_wiring::{Keys, LakeObjects};

const MAPPING: &str = "dataset: movs\nsource: movs\n\
    from: { source: entregas, table: movs.movs, window: { field: Fecha, days: 30 }, \
    load: { strategy: incremental } }\nfields:\n  \
    Documento: { column: documento, type: number }\n  \
    Nombre: { column: nombre, type: text }\n  \
    Valor: { column: valor, type: number }\n  \
    Fecha: { column: fecha, type: date }\n";

/// A mapping of `dataset` on the files source `source`, incremental with a
/// monthly reload; `keyed`: by `Documento`.
fn mapping_of(dataset: &str, source: &str, keyed: bool) -> String {
    let key = if keyed { "key: [Documento]\n" } else { "" };
    format!(
        "dataset: {dataset}\nsource: {dataset}\n{key}\
         from: {{ source: {source}, table: movs.movs, window: {{ field: Fecha, days: 30 }}, \
         load: {{ strategy: incremental, reload: {{ every: monthly }} }} }}\nfields:\n  \
         Documento: {{ column: documento, type: number }}\n  \
         Nombre: {{ column: nombre, type: text }}\n  \
         Valor: {{ column: valor, type: number }}\n  \
         Fecha: {{ column: fecha, type: date }}\n"
    )
}

/// The catalog's `main`: one mapping.
struct One {
    dataset: String,
    yaml: String,
}
#[async_trait::async_trait]
impl Catalog for One {
    async fn snapshot(&self, dataset: &str) -> Result<Option<CatalogSnapshot>, String> {
        Ok((dataset == self.dataset).then(|| CatalogSnapshot {
            commit: "c1".into(),
            mapping: self.yaml.clone(),
            others: Vec::new(),
            rules: Vec::new(),
        }))
    }
    async fn mappings(&self) -> Result<Vec<DatasetMapping>, String> {
        Ok(Vec::new())
    }
}

/// Windows-1252, `;`, decimal comma, `dd/mm/yyyy`: `n` good rows from
/// `first`, then a bad decimal and a short row.
fn delivery(first: u32, n: u32, day: u32) -> Vec<u8> {
    dated(first, n, &format!("{day:02}/12/2026"), 0)
}

/// As [`delivery`], every row dated `date`, `Valor` moved by `bump`.
fn dated(first: u32, n: u32, date: &str, bump: u32) -> Vec<u8> {
    let mut t = b"documento;nombre;valor;fecha\r\n".to_vec();
    for i in first..first + n {
        t.extend_from_slice(format!("{i};Ram").as_bytes());
        t.push(0xF3);
        let v = i + bump;
        t.extend_from_slice(format!("n {i};{v},25;{date}\r\n").as_bytes());
    }
    t.extend_from_slice(format!("{};Ana;no-es-numero;{date}\r\n", first + n).as_bytes());
    t.extend_from_slice(format!("{};Luis;3,5\r\n", first + n + 1).as_bytes());
    t
}

fn sha_of(bytes: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

struct Trino {
    http: reqwest::Client,
    base: String,
}

impl Trino {
    /// Runs one statement; its rows.
    async fn run(&self, sql: &str) -> Result<Vec<Vec<Value>>, String> {
        self.run_named(sql).await.map(|(_, rows)| rows)
    }

    /// Runs one statement; its columns' names and its rows.
    async fn run_named(&self, sql: &str) -> Result<(Vec<String>, Vec<Vec<Value>>), String> {
        let mut res: Value = self
            .http
            .post(format!("{}/v1/statement", self.base))
            .header("X-Trino-User", "lab")
            .body(sql.to_owned())
            .send()
            .await
            .map_err(|e| e.to_string())?
            .json()
            .await
            .map_err(|e| e.to_string())?;
        let mut rows = Vec::new();
        let mut names = Vec::new();
        loop {
            if names.is_empty() {
                if let Some(c) = res["columns"].as_array() {
                    names = c
                        .iter()
                        .filter_map(|c| c["name"].as_str().map(str::to_owned))
                        .collect();
                }
            }
            if let Some(e) = res.get("error") {
                return Err(e["message"].as_str().unwrap_or("error").to_owned());
            }
            if let Some(d) = res["data"].as_array() {
                rows.extend(d.iter().filter_map(|r| r.as_array().cloned()));
            }
            let Some(next) = res["nextUri"].as_str() else {
                return Ok((names, rows));
            };
            res = self
                .http
                .get(next)
                .header("X-Trino-User", "lab")
                .send()
                .await
                .map_err(|e| e.to_string())?
                .json()
                .await
                .map_err(|e| e.to_string())?;
        }
    }

    /// Runs a bundle as the job runner does; each statement's first row.
    async fn bundle(&self, b: &Bundle) -> BTreeMap<String, Vec<Value>> {
        let mut firsts: BTreeMap<String, Vec<Value>> = BTreeMap::new();
        let mut columns: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for s in &b.statements {
            if s.sql.contains("quality_gold") {
                continue;
            }
            if let Some(o) = &s.only_if_rows {
                let n = firsts
                    .get(&o.after)
                    .and_then(|r| r.first())
                    .and_then(Value::as_i64);
                if n.unwrap_or(0) == 0 {
                    continue;
                }
            }
            let mut values: Vec<(usize, String)> = Vec::new();
            for (i, p) in b.placeholders.iter().enumerate() {
                if let Some(from) = &p.from {
                    let Some(row) = firsts.get(&from.statement) else {
                        continue;
                    };
                    let at = columns[&from.statement]
                        .iter()
                        .position(|c| c == &from.column)
                        .unwrap_or(0);
                    let v = match &row[at] {
                        Value::String(s) => s.clone(),
                        v => v.to_string(),
                    };
                    values.push((i, v));
                }
            }
            let filled: Vec<(&quality::bundle::Placeholder, &str)> = values
                .iter()
                .map(|(i, v)| (&b.placeholders[*i], v.as_str()))
                .collect();
            let sql = quality::bundle::fill(&s.sql, &filled).unwrap_or_else(|| s.sql.clone());
            let (names, rows) = self
                .run_named(&sql)
                .await
                .unwrap_or_else(|e| panic!("{} statement {}: {e}\n{sql}", b.kind, s.id));
            columns.insert(s.id.clone(), names);
            firsts.insert(s.id.clone(), rows.into_iter().next().unwrap_or_default());
        }
        firsts
    }

    async fn count(&self, sql: &str) -> i64 {
        self.run(sql).await.unwrap()[0][0].as_i64().unwrap()
    }
}

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} not set"))
}

fn keys() -> Keys {
    let dir = env("FSE2E_DIR");
    let text = std::fs::read_to_string(format!("{dir}/secrets/root.env")).unwrap();
    let v: BTreeMap<&str, &str> = text.lines().filter_map(|l| l.split_once('=')).collect();
    Keys::fixed(
        &env("FSE2E_S3"),
        quality::lake::WAREHOUSE,
        v["RUSTFS_ACCESS_KEY"],
        v["RUSTFS_SECRET_KEY"],
    )
}

fn job<'a>(dataset: &'a str, run: &'a str, kind: &'a str, cut: Option<&'a str>) -> Job<'a> {
    Job {
        run,
        kind,
        dataset: Some(dataset),
        cut,
        attempt: 1,
        run_seq: None,
        catalog_commit: Some("c1"),
    }
}

fn lake(t: (String, String)) -> TablePath {
    TablePath {
        catalog: "lake".into(),
        namespace: t.0,
        table: t.1,
    }
}

struct Lab {
    source: &'static str,
    dataset: &'static str,
    _db: testkit::TestDb,
    pool: sqlx::PgPool,
    objects: Arc<LakeObjects>,
    trino: Trino,
    mapping: Mapping,
    listed: Vec<(String, String)>,
    bronze: TablePath,
    silver: TablePath,
    conv: Converter,
}

impl Lab {
    /// PostgreSQL, the source, the first delivery's layout saved, the
    /// source's catalog and the dataset's tables made.
    async fn new(first: &[u8]) -> Self {
        Self::of("entregas", "movs", MAPPING.into(), first).await
    }

    /// As [`Lab::new`], for `dataset` mapped by `yaml` on `source`.
    async fn of(source: &'static str, dataset: &'static str, yaml: String, first: &[u8]) -> Self {
        let db = testkit::spawn_test_db().await;
        sqlx::query("CREATE ROLE qd_queue LOGIN PASSWORD 'queue'")
            .execute(&db.pool)
            .await
            .unwrap();
        let mut migrator = quality_store::module_migrations::PgModuleMigrator::load(&db.pool)
            .await
            .unwrap();
        contracts::ModuleRegistry::new()
            .register(quality::module::QualityModule::default())
            .run_migrations(&mut migrator)
            .unwrap();
        migrator.run(&db.pool).await.unwrap();
        let pool = db.pool.clone();
        sqlx::query(
            "INSERT INTO quality.sources (name, driver, fields, secrets) \
             VALUES ($1, 'files', '{}', 'sealed:{}')",
        )
        .bind(source)
        .execute(&pool)
        .await
        .unwrap();
        // The layout guessed from the clean part and saved.
        let layout = quality_files::detect(&first[..first.len() - 50]).unwrap();
        let mut tx = pool.begin().await.unwrap();
        let save = ToSave {
            source,
            series: "movs",
            part: "movs",
            folder: "diario",
            pattern: Some("movs_{yyyymmdd}.csv"),
            layout: &layout,
            detected_from: Some("movs_20261218.csv"),
            saved_by: "steward",
        };
        files_layouts::save(&mut tx, &save).await.unwrap();
        tx.commit().await.unwrap();
        let objects = Arc::new(LakeObjects::fixed(reqwest::Client::new(), keys()));
        let mapping = Mapping::parse(&yaml).unwrap();
        let lab = Self {
            source,
            dataset,
            _db: db,
            conv: Converter {
                pool: pool.clone(),
                catalog: Arc::new(One {
                    dataset: dataset.into(),
                    yaml: yaml.clone(),
                }),
                lake: objects.clone(),
                spool: std::env::temp_dir(),
                locations: None,
            },
            pool,
            objects,
            trino: Trino {
                http: reqwest::Client::new(),
                base: env("FSE2E_TRINO"),
            },
            listed: files_layouts::listing(&layout),
            bronze: lake(quality::layers::bronze(&mapping)),
            silver: lake(quality::layers::silver(&mapping).unwrap()),
            mapping,
        };
        lab.catalog_and_tables().await;
        lab
    }

    async fn catalog_and_tables(&self) {
        let at = |prefix: String| format!("s3://{}/{prefix}", quality::lake::WAREHOUSE);
        let metastore = at(files::metastore_of(self.source));
        let loc = at(files::part_prefix(self.source, "diario", "movs", "movs"));
        let rej = at(files::rejects_prefix(self.source, "diario", "movs", "movs"));
        let parts = [quality_rules_trino::FilesPart {
            series: "movs",
            part: "movs",
            columns: &self.listed,
            location: &loc,
            rejects_location: &rej,
        }];
        let j = job(self.dataset, "c-0", "catalog", None);
        let cat = quality_jobs::catalog_files(&j, self.source, &metastore, &parts).unwrap();
        self.trino.bundle(&cat).await;
        let input = quality_jobs::PrepareInput {
            mapping: &self.mapping,
            bronze: self.bronze.clone(),
            silver: Some(self.silver.clone()),
            source_columns: &self.listed,
        };
        let prep =
            quality_jobs::prepare(&job(self.dataset, "p-0", "prepare", None), &input).unwrap();
        self.trino.bundle(&prep).await;
    }

    async fn land(&self, name: &str, bytes: &[u8], day: u32) {
        let sha = sha_of(bytes);
        let at = Utc.with_ymd_and_hms(2026, 12, day, 12, 0, 0).unwrap();
        let key = files::raw_key(self.source, "diario", name, &sha, at);
        let path = std::env::temp_dir().join(format!("fse2e-{sha}"));
        std::fs::write(&path, bytes).unwrap();
        let size = bytes.len() as u64;
        self.objects
            .put_file(&key, &path, size, &sha)
            .await
            .unwrap();
        std::fs::remove_file(&path).ok();
        let l = Landed {
            source: self.source,
            folder: "diario",
            name,
            sha256: &sha,
            size,
            key: &key,
            landed_by: "lander",
            service_account: None,
            landed_at: at,
        };
        files::record(&self.pool, &l).await.unwrap();
    }

    /// A cut's chain: convert, extract (the extract's done report kept, as
    /// a runner's would be), derive.
    async fn cut(&self, c: &str, extract: &str) -> Result<Counts, Failed> {
        let day: NaiveDate = c.parse().unwrap();
        let counts = self
            .conv
            .run(&format!("conv-{c}"), self.dataset, day)
            .await?;
        // As the compiler does: the picks recorded as the extract's load.
        self.open(day).await;
        let picks = quality::files_convert::record_load(&self.pool, (self.dataset, day, extract))
            .await
            .unwrap();
        let url = |k: &String| format!("s3://{}/{k}", quality::lake::WAREHOUSE);
        let paths: Vec<String> = picks.iter().map(|(k, _)| url(k)).collect();
        let rpaths: Vec<String> = picks
            .iter()
            .filter_map(|(_, r)| r.as_ref().map(url))
            .collect();
        let rejected = quality_rules_trino::mapped_columns(&self.mapping, &self.listed);
        let rejected: Vec<&str> = rejected.iter().map(String::as_str).collect();
        let cols: Vec<(String, String)> = self
            .listed
            .iter()
            .filter(|(n, _)| {
                self.mapping
                    .fields
                    .values()
                    .any(|f| quality::mapping::same_name(&f.value.column, n))
                    || PROVENANCE_COLUMNS.iter().any(|(p, _)| p == n)
            })
            .cloned()
            .collect();
        let input = FilesExtractInput {
            source: TablePath {
                catalog: format!("src_{}", self.source),
                namespace: "movs".into(),
                table: "movs".into(),
            },
            bronze: self.bronze.clone(),
            columns: &cols,
            rejected: &rejected,
            paths: &paths,
            reject_paths: &rpaths,
        };
        let ex =
            quality_jobs::extract_files(&job(self.dataset, extract, "extract", Some(c)), &input)
                .unwrap();
        self.trino.bundle(&ex).await;
        self.accepted(extract, day).await;
        self.derive(c, extract).await;
        Ok(counts)
    }

    /// The cut's row, as a schedule or a person opens it.
    async fn open(&self, day: NaiveDate) {
        sqlx::query(
            "INSERT INTO quality.cuts (dataset, cut, due_at) VALUES ($1, $2, now()) \
             ON CONFLICT DO NOTHING",
        )
        .bind(self.dataset)
        .bind(day)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    async fn accepted(&self, extract: &str, day: NaiveDate) {
        for sql in [
            "INSERT INTO quality.job_bundles (run, kind, dataset, cut, digest, bundle, asked_by) \
             VALUES ($1, 'extract', $3, $2, 'd', 'b', 'lab')",
            "INSERT INTO quality.job_reports (run, state, report, reported_by) \
             SELECT $1, 'done', '{}', 'lab' WHERE $2::date IS NOT NULL AND $3 <> ''",
        ] {
            sqlx::query(sql)
                .bind(extract)
                .bind(day)
                .bind(self.dataset)
                .execute(&self.pool)
                .await
                .unwrap();
        }
    }

    async fn derive(&self, c: &str, extract: &str) {
        let types: BTreeMap<String, String> = self
            .listed
            .iter()
            .map(|(n, t)| (n.clone(), quality_rules_trino::bronze_type(t).0))
            .collect();
        let input = quality_jobs::DeriveInput {
            mapping: &self.mapping,
            bronze: self.bronze.clone(),
            silver: self.silver.clone(),
            load: extract,
            bronze_types: &types,
        };
        let run = format!("d-{c}");
        let der =
            quality_jobs::derive(&job(self.dataset, &run, "derive", Some(c)), &input).unwrap();
        self.trino.bundle(&der).await;
    }

    async fn rows(&self, t: &TablePath, load: &str) -> i64 {
        let sql = format!(
            "SELECT count(*) FROM lake.\"{}\".\"{}\" WHERE _load = '{load}'",
            t.namespace, t.table
        );
        self.trino.count(&sql).await
    }

    fn rejects(&self) -> TablePath {
        quality_jobs::rejects_table(&self.bronze)
    }

    /// What the cut `c` (its accepted extract `load`) reads of silver
    /// across its loads, as an evaluate's `accepted_in` writes it: each
    /// row's document and `_file`, sorted; and the files it reads.
    async fn read_across(
        &self,
        c: &str,
        load: &str,
    ) -> (Vec<(u32, String)>, Vec<quality_files::FileRead>) {
        let day: NaiveDate = c.parse().unwrap();
        let reads = quality::files_convert::reads(&self.pool, self.dataset, day)
            .await
            .unwrap();
        let pieces: Vec<quality_rules_trino::FilePiece> = reads
            .iter()
            .map(|r| quality_rules_trino::FilePiece {
                cut: quality_rules_trino::Cut::parse(&r.cut.to_string()).unwrap(),
                load: r.load.clone(),
                file: r.file.clone(),
                order: r.order,
            })
            .collect();
        let cut = quality_rules_trino::Cut::parse(c).unwrap();
        let accepted = quality_rules_trino::Accepted {
            cut: &cut,
            load: Some(load),
            across: Some(quality_rules_trino::Across {
                column: "Fecha",
                pieces: &[],
                key: &self.mapping.key,
                deletions: false,
                files: Some(&pieces),
            }),
        };
        let from = format!(
            "lake.\"{}\".\"{}\"",
            self.silver.namespace, self.silver.table
        );
        let sql = format!(
            "SELECT CAST(\"Documento\" AS bigint), _file FROM {} t",
            quality_rules_trino::accepted_in(&from, &accepted).unwrap()
        );
        let mut rows: Vec<(u32, String)> = self
            .trino
            .run(&sql)
            .await
            .unwrap_or_else(|e| panic!("{e}\n{sql}"))
            .into_iter()
            .map(|r| {
                let doc = r[0].as_u64().unwrap();
                (
                    u32::try_from(doc).unwrap(),
                    r[1].as_str().unwrap().to_owned(),
                )
            })
            .collect();
        rows.sort();
        (rows, reads)
    }
}

/// What a landed content's good rows are: `(its _file, document)`.
fn rows_of(name: &str, bytes: &[u8], first: u32, n: u32) -> Vec<(String, u32)> {
    let file = quality_files::file_value(&sha_of(bytes), name);
    (first..first + n).map(|d| (file.clone(), d)).collect()
}

/// The reference: what `rows_read` says the cut reads of `all`, sorted as
/// the engine's answer.
fn expected(
    reads: &[quality_files::FileRead],
    all: &[(String, u32)],
    keyed: bool,
) -> Vec<(u32, String)> {
    let mut out: Vec<(u32, String)> = quality_files::rows_read(reads, all, keyed)
        .into_iter()
        .map(|(f, d)| (*d, f.clone()))
        .collect();
    out.sort();
    out
}

#[tokio::test]
#[ignore = "needs the RustFS and Trino lab (FSE2E_DIR, FSE2E_S3, FSE2E_TRINO)"]
async fn files_lab() {
    let first = delivery(1, 20, 18);
    let lab = Lab::new(&first).await;
    lab.land("movs_20261218.csv", &first, 18).await;
    let (b, r) = (&lab.bronze, lab.rejects());

    let e1 = "00000000-0000-4000-8000-000000000001";
    let c1 = lab.cut("2026-12-19", e1).await.unwrap();
    let (bronze1, silver1) = (lab.rows(b, e1).await, lab.rows(&lab.silver, e1).await);
    let lines = lab
        .trino
        .run(&format!(
            "SELECT _line, _column, _reason, valor IS NOT NULL FROM lake.\"{}\".\"{}\" \
             WHERE _load = '{e1}' ORDER BY _line",
            r.namespace, r.table
        ))
        .await
        .unwrap();
    let accent = lab
        .trino
        .count(&format!(
            "SELECT count(*) FROM lake.\"{}\".\"{}\" WHERE strpos(nombre, 'ó') > 0",
            b.namespace, b.table
        ))
        .await;
    println!("cut 2026-12-19: convert {c1:?}; bronze {bronze1}, silver {silver1}, with ó {accent}, rejects {lines:?}");
    assert_eq!((bronze1, silver1, accent), (20, 20, 20));
    assert_eq!(lines.len(), 2);

    // A second delivery the next day: the incremental cut reads only it.
    lab.land("movs_20261219.csv", &delivery(100, 5, 19), 19)
        .await;
    let e2 = "00000000-0000-4000-8000-000000000002";
    let c2 = lab.cut("2026-12-20", e2).await.unwrap();
    let counts = (
        lab.rows(b, e2).await,
        lab.rows(&lab.silver, e2).await,
        lab.rows(&r, e2).await,
    );
    println!("cut 2026-12-20: convert {c2:?}; bronze, silver, rejects {counts:?}");
    assert_eq!(counts, (5, 5, 2));

    // A delivery whose column is gone fails the cut before anything loads.
    let gone = b"documento;nombre;fecha\r\n1;Ana;20/12/2026\r\n";
    lab.land("movs_20261220.csv", gone, 20).await;
    let failed = lab
        .cut("2026-12-21", "00000000-0000-4000-8000-000000000003")
        .await
        .unwrap_err();
    println!("cut 2026-12-21: {} ({})", failed.class, failed.message);
    assert_eq!(failed.class, "source_column_gone");
}

/// `source` deleted: its rows here go, then every object under its prefix
/// in the lake; another source's (`filas`) stay.
async fn deleted(lab: &Lab, source: &str) {
    let mut tx = lab.pool.begin().await.unwrap();
    let forgotten = quality::files_source_delete::forget(&mut tx, source, "lab")
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let prefix = quality::files_source_delete::prefix(source);
    let (before, _) = lab.objects.list_under(&prefix, None).await.unwrap();
    let pending = quality::files_source_delete::pending(&lab.pool, source)
        .await
        .unwrap()
        .unwrap();
    let removal =
        quality::files_source_delete::empty_lake(&lab.pool, lab.objects.as_ref(), &pending)
            .await
            .unwrap();
    let (after, _) = lab.objects.list_under(&prefix, None).await.unwrap();
    println!(
        "{source} deleted: {forgotten:?}; lake {} ({} objects listed before, {} removed, {} left)",
        removal.lake,
        before.len(),
        removal.objects_removed,
        after.len()
    );
    assert_eq!(removal.lake, "done");
    assert!(after.is_empty());
    let (other, _) = lab
        .objects
        .list_under(&quality::files_source_delete::prefix("filas"), None)
        .await
        .unwrap();
    assert!(!other.is_empty(), "another source's objects stay");
}

#[tokio::test]
#[ignore = "needs the RustFS and Trino lab (FSE2E_DIR, FSE2E_S3, FSE2E_TRINO)"]
async fn files_lab_rows() {
    for keyed in [false, true] {
        let (source, dataset) = if keyed {
            ("llaves", "movk")
        } else {
            ("filas", "movf")
        };
        let f1 = dated(1, 20, "18/12/2026", 0);
        let lab = Lab::of(source, dataset, mapping_of(dataset, source, keyed), &f1).await;
        let mut all = rows_of("movs_20261218.csv", &f1, 1, 20);
        lab.land("movs_20261218.csv", &f1, 18).await;
        let e1 = "00000000-0000-4000-8000-000000000011";
        lab.cut("2026-12-19", e1).await.unwrap();
        let (got, reads) = lab.read_across("2026-12-19", e1).await;
        assert_eq!(got, expected(&reads, &all, keyed));
        println!(
            "{dataset} 2026-12-19: {} rows from {} files",
            got.len(),
            reads.len()
        );

        // Two files the next day: one whose rows are dated a month before
        // and overlap the first's documents; one late, named before the
        // first. Both loaded whole, whatever their names and dates say.
        let f2 = dated(10, 5, "15/11/2026", 1000);
        let late = dated(1, 3, "01/10/2026", 2000);
        lab.land("movs_20261219.csv", &f2, 19).await;
        lab.land("movs_20261201.csv", &late, 19).await;
        all.extend(rows_of("movs_20261219.csv", &f2, 10, 5));
        all.extend(rows_of("movs_20261201.csv", &late, 1, 3));
        let e2 = "00000000-0000-4000-8000-000000000012";
        let c2 = lab.cut("2026-12-20", e2).await.unwrap();
        assert_eq!(c2["files"], 2);
        let (got, reads) = lab.read_across("2026-12-20", e2).await;
        assert_eq!(got, expected(&reads, &all, keyed));
        println!(
            "{dataset} 2026-12-20: {} rows from {} files",
            got.len(),
            reads.len()
        );
        assert_eq!(got.len(), if keyed { 20 } else { 28 });

        // A correction: the day-19 file landed again with other content.
        let f2b = dated(10, 2, "15/11/2026", 3000);
        lab.land("movs_20261219.csv", &f2b, 20).await;
        all.extend(rows_of("movs_20261219.csv", &f2b, 10, 2));
        let e3 = "00000000-0000-4000-8000-000000000013";
        let c3 = lab.cut("2026-12-21", e3).await.unwrap();
        assert_eq!(c3["files"], 1);
        let (got, reads) = lab.read_across("2026-12-21", e3).await;
        assert_eq!(got, expected(&reads, &all, keyed));
        let old = quality_files::file_value(&sha_of(&f2), "movs_20261219.csv");
        assert!(
            got.iter().all(|(_, f)| *f != old),
            "a replaced file is not read"
        );
        println!(
            "{dataset} 2026-12-21 (correction): {} rows from {} files",
            got.len(),
            reads.len()
        );
        assert_eq!(got.len(), if keyed { 20 } else { 25 });

        // The first cut of January reloads every current file; the cut
        // reads them from that load only (`maintain` retires the others).
        let e4 = "00000000-0000-4000-8000-000000000014";
        let c4 = lab.cut("2027-01-04", e4).await.unwrap();
        assert_eq!(c4["files"], 3);
        let (got, reads) = lab.read_across("2027-01-04", e4).await;
        assert_eq!(got, expected(&reads, &all, keyed));
        let kept = quality_files::loads_read(&reads);
        assert_eq!(
            kept.into_iter().map(|(_, l)| l).collect::<Vec<_>>(),
            [e4.to_string()]
        );
        println!(
            "{dataset} 2027-01-04 (reload): {} rows from {} files, all from its own load",
            got.len(),
            reads.len()
        );

        // The keyed source deleted: its rows here go, then its objects in
        // the lake, every one under its prefix; the other source's stay.
        if !keyed {
            continue;
        }
        deleted(&lab, source).await;
    }
}

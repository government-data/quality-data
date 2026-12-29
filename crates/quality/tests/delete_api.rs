//! Deleting a dataset (decision 0113) or a table of the lake (decisions
//! 0055 and 0061), on an ephemeral PostgreSQL, the catalog and the lake in
//! memory: a dataset goes for good (its bronze and silver tables, its rows,
//! its mapping on `main`, its gold by a `retract` tried again until done)
//! or keeping its metadata to map it again (restored with its rules); a
//! loose lake table goes; the name typed again, a running cut, a dataset
//! read by another's rules, an approved campaign and the permission are
//! checked first, and each mode is audited. Synthetic names and rows only.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Extension;
use axum::Router;
use contracts::{Access, AuditEntry, AuditTrail, Caller, Change, Module, ModuleRegistry};
use quality::catalog::{Catalog, CatalogSnapshot, DatasetMapping, RulesSource};
use quality::draft_api::{Approval, DraftCatalog, DraftFiles, DraftInfo, FileEdit, FileSaved};
use quality::lake::TableCatalog;
use quality::module::QualityModule;
use quality::source_store::Sealer;
use quality_store::module_migrations::PgModuleMigrator;
use serde_json::{json, Value};
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;

fn mapping(dataset: &str) -> String {
    format!("dataset: {dataset}\nsource: {dataset}\nkey: [Id]\nfields:\n  Id: {{ column: id, type: text }}\n  Code: {{ column: code, type: text, description: Kept }}\n")
}

/// A dataset's files: its mapping and rules.
type Files = (String, Vec<RulesSource>);

fn files(dataset: &str) -> Files {
    let rules = if dataset == "ledger" {
        // `ledger`'s rules read `cards`.
        "dataset: ledger\nreferences:\n  c: { dataset: cards, key: Code }\nrules: []\n".to_string()
    } else {
        format!("dataset: {dataset}\nrules: []\n")
    };
    let file = RulesSource {
        file: "reglas_globales.yaml".into(),
        yaml: rules,
    };
    (mapping(dataset), vec![file])
}

/// `main` (`loans`, `cards`, `ledger` at first), and its history: what a
/// dataset had at commit `c1` before it left `main`.
struct Main {
    on: Mutex<BTreeMap<String, Files>>,
    gone: Mutex<BTreeMap<String, Files>>,
}
impl Default for Main {
    fn default() -> Self {
        let on = ["loans", "cards", "ledger"]
            .iter()
            .map(|d| (d.to_string(), files(d)))
            .collect();
        Self {
            on: Mutex::new(on),
            gone: Mutex::default(),
        }
    }
}
impl Main {
    fn has(&self, dataset: &str) -> bool {
        self.on.lock().unwrap().contains_key(dataset)
    }
    fn snap(&self, dataset: &str, f: &Files) -> CatalogSnapshot {
        let others = self
            .on
            .lock()
            .unwrap()
            .iter()
            .filter(|(d, _)| *d != dataset)
            .map(|(d, (m, _))| DatasetMapping {
                dataset: d.clone(),
                yaml: m.clone(),
            })
            .collect();
        CatalogSnapshot {
            commit: "c1".into(),
            mapping: f.0.clone(),
            rules: f.1.clone(),
            others,
        }
    }
}
#[async_trait::async_trait]
impl Catalog for Main {
    async fn snapshot(&self, dataset: &str) -> Result<Option<CatalogSnapshot>, String> {
        let f = self.on.lock().unwrap().get(dataset).cloned();
        Ok(f.map(|f| self.snap(dataset, &f)))
    }
    async fn mappings(&self) -> Result<Vec<DatasetMapping>, String> {
        Ok(self
            .on
            .lock()
            .unwrap()
            .iter()
            .map(|(d, (m, _))| DatasetMapping {
                dataset: d.clone(),
                yaml: m.clone(),
            })
            .collect())
    }
    async fn snapshot_at(
        &self,
        dataset: &str,
        commit: &str,
    ) -> Result<Option<CatalogSnapshot>, String> {
        assert_eq!(commit, "c1");
        let f = self.gone.lock().unwrap().get(dataset).cloned();
        Ok(f.map(|f| self.snap(dataset, &f)))
    }
}
#[async_trait::async_trait]
impl DraftCatalog for Main {
    async fn list(&self, _: &str) -> Result<Vec<DraftInfo>, String> {
        Ok(Vec::new())
    }
    async fn read(&self, _: &str, _: &str) -> Result<Option<DraftFiles>, String> {
        Ok(None)
    }
    async fn approve(&self, _: &str, _: &str, _: &str) -> Result<Approval, String> {
        unreachable!("not here")
    }
    async fn discard(&self, _: &str) -> Result<bool, String> {
        unreachable!("not here")
    }
    async fn save_file(&self, _: &FileEdit<'_>, _: bool) -> Result<FileSaved, String> {
        unreachable!("not here")
    }
    async fn remove_dataset(&self, dataset: &str, _: &str) -> Result<bool, String> {
        let f = self.on.lock().unwrap().remove(dataset);
        if let Some(f) = &f {
            self.gone.lock().unwrap().insert(dataset.into(), f.clone());
        }
        Ok(f.is_some())
    }
}
#[async_trait::async_trait]
impl quality::job_map::Drafts for Main {
    async fn publish(
        &self,
        dataset: &str,
        mapping: &str,
        rules: &[(String, String)],
    ) -> Result<Option<String>, String> {
        let mut on = self.on.lock().unwrap();
        if on.contains_key(dataset) {
            return Ok(None);
        }
        let rules = rules
            .iter()
            .map(|(f, y)| RulesSource {
                file: f.clone(),
                yaml: y.clone(),
            })
            .collect();
        on.insert(dataset.into(), (mapping.into(), rules));
        Ok(Some("c2".into()))
    }
}

/// Manages `loans` (every dataset if `all`), and approves its rules if
/// `approves`.
struct Manager {
    all: bool,
    approves: bool,
}
impl Access for Manager {
    fn can(&self, action: &str, resource: &str) -> bool {
        let (kind, name) = resource.split_once('/').unwrap_or((resource, ""));
        let ours = name == "loans" || self.all;
        match action {
            "quality:ManageDatasets" => kind == "dataset" && ours,
            "quality:ApproveRules" => kind == "catalog" && ours && self.approves,
            _ => false,
        }
    }
    fn can_some(&self, action: &str) -> bool {
        self.can(action, "dataset/loans") || self.can(action, "catalog/loans")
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

struct Plain;
impl Sealer for Plain {
    fn seal(&self, plain: &str) -> Result<String, String> {
        Ok(plain.into())
    }
    fn open(&self, sealed: &str) -> Result<String, String> {
        Ok(sealed.into())
    }
}

/// The lake's tables, by `namespace.table`, with their prefix.
#[derive(Debug, Default)]
struct Tables(Mutex<Vec<(String, String)>>);
#[async_trait::async_trait]
impl TableCatalog for Tables {
    async fn ensure_namespace(&self, _: &str, _: &str) -> Result<(), String> {
        Ok(())
    }
    async fn tables(&self, _: &str, namespace: &str) -> Result<Vec<String>, String> {
        let tables = self.0.lock().unwrap();
        Ok(tables
            .iter()
            .filter_map(|(n, _)| n.strip_prefix(&format!("{namespace}.")).map(str::to_string))
            .collect())
    }
    async fn table_prefix(
        &self,
        _: &str,
        namespace: &str,
        table: &str,
    ) -> Result<Option<String>, String> {
        let name = format!("{namespace}.{table}");
        let tables = self.0.lock().unwrap();
        Ok(tables
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, p)| p.clone()))
    }
    async fn drop_table(&self, _: &str, namespace: &str, table: &str) -> Result<bool, String> {
        let mut tables = self.0.lock().unwrap();
        let before = tables.len();
        tables.retain(|(t, _)| t != &format!("{namespace}.{table}"));
        Ok(tables.len() < before)
    }
}

struct Fixture {
    db: testkit::TestDb,
    router: Router,
    main: Arc<Main>,
    tables: Arc<Tables>,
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
    // Rows of `loans` and of `cards`, as cuts and schedules leave them.
    for dataset in ["loans", "cards"] {
        for sql in [
            "INSERT INTO quality.schedules (cron, fires, dataset) VALUES ('0 6 * * *', 'cut', $1)",
            "INSERT INTO quality.cuts (dataset, cut, state, due_at) VALUES ($1, DATE '2026-11-01', 'done', now())",
            "INSERT INTO quality.run_summary (dataset, cut, job_id, records, duration_ms, rules_commit)
             VALUES ($1, DATE '2026-11-01', gen_random_uuid(), 3, 1, 'c1')",
            "INSERT INTO quality.rule_results (dataset, cut, rule, applies, failures)
             VALUES ($1, DATE '2026-11-01', 'R1', 3, 1)",
            "INSERT INTO quality.cut_origins (dataset, cut, source, table_name)
             VALUES ($1, DATE '2026-11-01', 'src', 'T')",
            "INSERT INTO quality.load_observations
                 (run, source, source_table, dataset, cut, rows_loaded, slot, verdict)
             VALUES (gen_random_uuid()::text, 'src', $1, $1, DATE '2026-11-01', 3, 'all', 'learning')",
            "INSERT INTO quality.load_baselines
                 (source, source_table, slot, center, dispersion, n, state)
             VALUES ('src', $1, 'all', 3, 0, 1, '{}')",
        ] {
            sqlx::query(sql).bind(dataset).execute(&db.pool).await.unwrap();
        }
    }
    let app = PgPoolOptions::new()
        .max_connections(4)
        .connect_with(options)
        .await
        .unwrap();
    let main = Arc::new(Main::default());
    let tables = Arc::new(Tables::default());
    for t in [
        "loans_bronze.loans",
        "loans_silver.loans",
        "cards_bronze.cards",
        "cards_silver.cards",
        "loose_bronze.orphan",
    ] {
        tables.0.lock().unwrap().push((t.into(), "tables/x".into()));
    }
    let router = QualityModule::default()
        .with_tables(tables.clone())
        .with_sources(app, Arc::new(Plain), Some(main.clone() as Arc<dyn Catalog>))
        .with_drafts(main.clone())
        .with_map_drafts(main.clone())
        .user_router();
    Fixture {
        db,
        router,
        main,
        tables,
        log: Arc::default(),
    }
}

impl Fixture {
    async fn delete(&self, all: bool, uri: &str, confirm: &str) -> (StatusCode, Value) {
        let body = json!({ "confirm": confirm });
        self.ask(
            Manager {
                all,
                approves: true,
            },
            "DELETE",
            uri,
            body,
        )
        .await
    }

    async fn ask(&self, who: Manager, method: &str, uri: &str, body: Value) -> (StatusCode, Value) {
        let caller = Caller::new(
            "00000000-0000-0000-0000-0000000000a1".into(),
            None,
            "192.0.2.1".into(),
            None,
            Arc::new(who),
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

    async fn delete_dataset(&self, dataset: &str, body: Value) -> (StatusCode, Value) {
        let who = Manager {
            all: true,
            approves: true,
        };
        self.ask(who, "DELETE", &format!("/quality/datasets/{dataset}"), body)
            .await
    }

    async fn count(&self, sql: &str, dataset: &str) -> i64 {
        sqlx::query_scalar(sql)
            .bind(dataset)
            .fetch_one(&self.db.pool)
            .await
            .unwrap()
    }

    fn last_audit(&self) -> (String, Change) {
        let last = self.log.0.lock().unwrap().last().cloned().unwrap();
        (last.resource, last.change)
    }

    async fn rows(&self, dataset: &str) -> i64 {
        sqlx::query_scalar(
            "SELECT (SELECT count(*) FROM quality.schedules WHERE dataset = $1)
                  + (SELECT count(*) FROM quality.cuts WHERE dataset = $1)
                  + (SELECT count(*) FROM quality.run_summary WHERE dataset = $1)
                  + (SELECT count(*) FROM quality.rule_results WHERE dataset = $1)
                  + (SELECT count(*) FROM quality.cut_origins WHERE dataset = $1)
                  + (SELECT count(*) FROM quality.load_observations WHERE dataset = $1)
                  + (SELECT count(*) FROM quality.load_baselines WHERE source_table = $1)",
        )
        .bind(dataset)
        .fetch_one(&self.db.pool)
        .await
        .unwrap()
    }

    fn in_lake(&self, table: &str) -> bool {
        self.tables
            .0
            .lock()
            .unwrap()
            .iter()
            .any(|(t, _)| t == table)
    }
}

#[tokio::test]
async fn a_dataset_is_deleted_for_good() {
    let f = fixture().await;
    assert_eq!(f.rows("loans").await, 7);
    // Never deleted: no body, not a refusal (a new table's form asks).
    let manager = Manager {
        all: true,
        approves: true,
    };
    let (status, out) = f
        .ask(
            manager,
            "GET",
            "/quality/datasets/loans/deletion",
            Value::Null,
        )
        .await;
    assert_eq!((status, out), (StatusCode::NO_CONTENT, Value::Null));
    let (status, out) = f.delete(false, "/quality/datasets/loans", "loan").await;
    assert_eq!(
        (status, out["error"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("confirm"))
    );
    assert_eq!(
        f.delete(false, "/quality/datasets/cards", "cards").await.0,
        StatusCode::FORBIDDEN
    );
    let only_manages = Manager {
        all: false,
        approves: false,
    };
    let body = json!({ "mode": "all", "confirm": "loans" });
    assert_eq!(
        f.ask(
            only_manages,
            "DELETE",
            "/quality/datasets/loans",
            body.clone()
        )
        .await
        .0,
        StatusCode::FORBIDDEN,
        "it writes the rules on main: ApproveRules too"
    );

    sqlx::query("UPDATE quality.cuts SET state = 'extracting' WHERE dataset = 'loans'")
        .execute(&f.db.pool)
        .await
        .unwrap();
    let (status, out) = f.delete_dataset("loans", body.clone()).await;
    assert_eq!(
        (status, out["error"].as_str()),
        (StatusCode::CONFLICT, Some("running"))
    );
    sqlx::query("UPDATE quality.cuts SET state = 'done' WHERE dataset = 'loans'")
        .execute(&f.db.pool)
        .await
        .unwrap();

    let (status, out) = f.delete_dataset("loans", body).await;
    assert_eq!(status, StatusCode::OK, "{out}");
    assert_eq!(
        (out["mode"].as_str(), out["state"].as_str()),
        (Some("all"), Some("removing"))
    );
    assert_eq!(f.rows("loans").await, 0, "its schedules, cuts and results");
    assert!(!f.in_lake("loans_bronze.loans"), "its bronze table");
    assert!(!f.in_lake("loans_silver.loans"), "its silver table");
    assert!(!f.main.has("loans"), "its mapping and rules off main");
    assert_eq!(f.rows("cards").await, 7, "another dataset stays");
    assert!(f.in_lake("cards_bronze.cards") && f.in_lake("cards_silver.cards"));
    assert_eq!(
        f.last_audit(),
        ("dataset/loans/deleted-for-good".into(), Change::Deleted)
    );
    // Its gold: a `retract` of the dataset (next test).
}

#[tokio::test]
async fn a_dataset_s_gold_removal_is_tried_again_until_done() {
    let f = fixture().await;
    let (status, _) = f
        .delete_dataset("loans", json!({ "mode": "all", "confirm": "loans" }))
        .await;
    assert_eq!(status, StatusCode::OK);
    // Its prepare forgotten by the orchestrator: one made again with the
    // same columns makes its tables again; sent until taken, a send not
    // taken for a later ask.
    let pool = &f.db.pool;
    let sent = quality::setup_forgets::pending(pool).await.unwrap();
    let keys: Vec<&str> = sent.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(keys, ["dataset:loans"]);
    quality::setup_forgets::ask(pool, "dataset:loans")
        .await
        .unwrap();
    quality::setup_forgets::done(pool, &sent).await.unwrap();
    let again = quality::setup_forgets::pending(pool).await.unwrap();
    assert_eq!(again.len(), 1, "asked again after it was sent");
    quality::setup_forgets::done(pool, &again).await.unwrap();
    assert!(quality::setup_forgets::pending(pool)
        .await
        .unwrap()
        .is_empty());
    // Its gold: a `retract` of the dataset, its rules user kept meanwhile.
    let retracts = "SELECT count(*) FROM quality.jobs WHERE kind = 'retract' AND dataset = $1";
    assert_eq!(f.count(retracts, "loans").await, 1);
    let pending = quality::dataset_delete::gold_pending(&f.db.pool)
        .await
        .unwrap();
    assert_eq!(pending, ["loans"]);
    sqlx::query(
        "UPDATE quality.jobs SET state = 'failed', finished_at = now() - interval '5 minutes'
                  WHERE kind = 'retract'",
    )
    .execute(&f.db.pool)
    .await
    .unwrap();
    let again = quality::dataset_delete::retry_gold(&f.db.pool)
        .await
        .unwrap();
    assert_eq!(again.len(), 1, "tried again after its backoff");
    assert!(quality::dataset_delete::retry_gold(&f.db.pool)
        .await
        .unwrap()
        .is_empty());
    sqlx::query("UPDATE quality.jobs SET state = 'done' WHERE id = $1")
        .bind(again[0])
        .execute(&f.db.pool)
        .await
        .unwrap();
    quality::dataset_delete::retry_gold(&f.db.pool)
        .await
        .unwrap();
    assert!(quality::dataset_delete::gold_pending(&f.db.pool)
        .await
        .unwrap()
        .is_empty());
    let (status, out) = f
        .ask(
            Manager {
                all: true,
                approves: true,
            },
            "GET",
            "/quality/datasets/loans/deletion",
            Value::Null,
        )
        .await;
    assert_eq!(
        (status, out["state"].as_str()),
        (StatusCode::OK, Some("removed"))
    );
    assert_eq!(
        f.delete_dataset("loans", json!({ "mode": "all", "confirm": "loans" }))
            .await
            .0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn a_dataset_read_by_others_or_in_an_approved_campaign_is_not_deleted() {
    let f = fixture().await;
    let (status, out) = f.delete_dataset("cards", json!({ "mode": "keep" })).await;
    assert_eq!(
        (status, out["error"].as_str(), out["names"].clone()),
        (StatusCode::CONFLICT, Some("referenced"), json!(["ledger"]))
    );
    sqlx::query(
        "INSERT INTO quality.campaigns (id, name, datasets, rules, advisors, starts_on, ends_on,
                goal, schedule, state, created_by, updated_by, approved_at)
         VALUES (gen_random_uuid(), 'Prueba', ARRAY['loans'], '[]', '{}', DATE '2026-12-01',
                 DATE '2026-12-31', '{}', '{}', 'approved', 'a', 'a', now())",
    )
    .execute(&f.db.pool)
    .await
    .unwrap();
    let (status, out) = f
        .delete_dataset("loans", json!({ "mode": "all", "confirm": "loans" }))
        .await;
    assert_eq!(
        (status, out["error"].as_str(), out["names"].clone()),
        (
            StatusCode::CONFLICT,
            Some("campaign_active"),
            json!(["Prueba"])
        )
    );
    assert!(
        f.main.has("loans") && f.main.has("cards"),
        "nothing changed"
    );
    assert_eq!(f.rows("loans").await, 7);
    // Withdrawn, it no longer holds the dataset.
    sqlx::query("UPDATE quality.campaigns SET state = 'withdrawn', withdrawn_at = now()")
        .execute(&f.db.pool)
        .await
        .unwrap();
    let (status, _) = f.delete_dataset("loans", json!({ "mode": "keep" })).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn a_dataset_deleted_keeping_its_metadata_comes_back_with_its_rules() {
    let f = fixture().await;
    let (status, out) = f.delete_dataset("loans", json!({ "mode": "keep" })).await;
    assert_eq!(status, StatusCode::OK, "{out}");
    assert_eq!(
        (out["mode"].as_str(), out["state"].as_str()),
        (Some("keep"), Some("kept"))
    );
    assert_eq!(out["rules_files"], json!(["reglas_globales.yaml"]));
    assert_eq!(out["fields"], 2);
    assert!(!f.main.has("loans"), "off main");
    assert_eq!(f.rows("loans").await, 7, "its history stays");
    assert!(f.in_lake("loans_bronze.loans") && f.in_lake("loans_silver.loans"));
    let on = "SELECT count(*) FROM quality.schedules WHERE dataset = $1 AND enabled";
    assert_eq!(f.count(on, "loans").await, 0, "no more cuts");
    let retracts = "SELECT count(*) FROM quality.jobs WHERE kind = 'retract' AND dataset = $1";
    assert_eq!(f.count(retracts, "loans").await, 0, "gold stays");
    assert_eq!(
        f.last_audit(),
        (
            "dataset/loans/deleted-keeping-metadata".into(),
            Change::Deleted
        )
    );

    // Mapped again under its name: a proposal waits, which the restore puts aside.
    sqlx::query(
        "WITH j AS (INSERT INTO quality.jobs (kind, dataset, state) VALUES ('map', 'loans', 'done') RETURNING id)
         INSERT INTO quality.map_samples (job, dataset, profile) SELECT id, 'loans', '{}' FROM j",
    )
    .execute(&f.db.pool)
    .await
    .unwrap();

    let who = || Manager {
        all: false,
        approves: true,
    };
    let (status, out) = f
        .ask(
            who(),
            "POST",
            "/quality/datasets/loans/restore",
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{out}");
    assert_eq!(
        (out["rules_files"].as_u64(), out["fields"].as_u64()),
        (Some(1), Some(2))
    );
    let waiting = "SELECT count(*) FROM quality.map_samples WHERE dataset = $1";
    assert_eq!(f.count(waiting, "loans").await, 0, "its proposal put aside");
    let aside = "SELECT count(*) FROM quality.map_discards d JOIN quality.jobs j ON j.id = d.job WHERE j.dataset = $1";
    assert_eq!(f.count(aside, "loans").await, 1);
    assert!(f.main.has("loans"), "on main again");
    assert_eq!(
        f.main.on.lock().unwrap()["loans"],
        files("loans"),
        "the same mapping and rules"
    );
    assert_eq!(f.count(on, "loans").await, 1, "its schedule on again");
    assert_eq!(
        f.last_audit(),
        ("dataset/loans/restored".into(), Change::Created)
    );
    let (status, out) = f
        .ask(
            who(),
            "POST",
            "/quality/datasets/loans/restore",
            Value::Null,
        )
        .await;
    assert_eq!(
        (status, out["error"].as_str()),
        (StatusCode::CONFLICT, Some("dataset_exists"))
    );
    let (_, out) = f
        .ask(
            who(),
            "GET",
            "/quality/datasets/loans/deletion",
            Value::Null,
        )
        .await;
    assert_eq!(out["state"], "restored");
}

/// Kept, then deleted for good: the kept mapping names its lake tables.
#[tokio::test]
async fn a_kept_dataset_may_then_be_deleted_for_good() {
    let f = fixture().await;
    let who = || Manager {
        all: false,
        approves: true,
    };
    f.delete_dataset("loans", json!({ "mode": "keep" })).await;
    f.ask(
        who(),
        "POST",
        "/quality/datasets/loans/restore",
        Value::Null,
    )
    .await;
    let (status, out) = f.delete_dataset("loans", json!({ "mode": "keep" })).await;
    assert_eq!(
        (status, out["error"].as_str()),
        (StatusCode::CONFLICT, Some("running")),
        "the restore opened its first cut"
    );
    sqlx::query("UPDATE quality.cuts SET state = 'done' WHERE dataset = 'loans'")
        .execute(&f.db.pool)
        .await
        .unwrap();
    let (status, _) = f.delete_dataset("loans", json!({ "mode": "keep" })).await;
    assert_eq!(status, StatusCode::OK);
    let (status, out) = f
        .delete_dataset("loans", json!({ "mode": "all", "confirm": "loans" }))
        .await;
    assert_eq!(
        (status, out["state"].as_str()),
        (StatusCode::OK, Some("removing"))
    );
    assert!(!f.in_lake("loans_bronze.loans"));
    assert_eq!(f.rows("loans").await, 0);
    let (status, out) = f
        .ask(
            who(),
            "POST",
            "/quality/datasets/loans/restore",
            Value::Null,
        )
        .await;
    assert_eq!(
        (status, out["error"].as_str()),
        (StatusCode::NOT_FOUND, Some("not_kept"))
    );
}

#[tokio::test]
async fn a_loose_lake_table_is_deleted_and_one_a_dataset_reads_is_not() {
    let f = fixture().await;
    let loose = "/quality/lake/tables/loose_bronze/orphan";
    assert_eq!(
        f.delete(false, loose, "loose_bronze.orphan").await.0,
        StatusCode::FORBIDDEN,
        "every dataset's manager"
    );
    let (status, out) = f.delete(true, loose, "orphan").await;
    assert_eq!(
        (status, out["error"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("confirm"))
    );
    let (status, out) = f
        .delete(
            true,
            "/quality/lake/tables/cards_bronze/cards",
            "cards_bronze.cards",
        )
        .await;
    assert_eq!(
        (status, out["error"].as_str()),
        (StatusCode::CONFLICT, Some("in_use"))
    );
    assert!(f.in_lake("cards_bronze.cards"));
    let (status, _) = f
        .delete(
            true,
            "/quality/lake/tables/cards_silver/cards",
            "cards_silver.cards",
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "its silver table too");

    assert_eq!(
        f.delete(true, loose, "loose_bronze.orphan").await.0,
        StatusCode::NO_CONTENT
    );
    assert!(!f.in_lake("loose_bronze.orphan"));
    let last = f.log.0.lock().unwrap().last().cloned().unwrap();
    assert_eq!(
        (last.resource.as_str(), last.change),
        ("lake/loose_bronze.orphan", Change::Deleted)
    );
    assert_eq!(
        f.delete(true, loose, "loose_bronze.orphan").await.0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn a_namespace_goes_with_all_its_tables_unless_a_dataset_reads_one() {
    let f = fixture().await;
    f.tables
        .0
        .lock()
        .unwrap()
        .push(("loose_bronze.other".into(), "tables/y".into()));
    let (status, out) = f
        .delete(
            true,
            "/quality/lake/namespaces/cards_bronze",
            "cards_bronze",
        )
        .await;
    assert_eq!(
        (status, out["error"].as_str()),
        (StatusCode::CONFLICT, Some("in_use"))
    );
    let loose = "/quality/lake/namespaces/loose_bronze";
    assert_eq!(
        f.delete(false, loose, "loose_bronze").await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        f.delete(true, loose, "loose").await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        f.delete(true, loose, "loose_bronze").await.0,
        StatusCode::NO_CONTENT
    );
    assert!(
        !f.in_lake("loose_bronze.orphan") && !f.in_lake("loose_bronze.other"),
        "every table of it"
    );
    assert!(f.in_lake("cards_bronze.cards"), "another namespace stays");
    let last = f.log.0.lock().unwrap().last().cloned().unwrap();
    assert_eq!(
        (last.resource.as_str(), last.change),
        ("lake/loose_bronze", Change::Deleted)
    );
    assert_eq!(
        f.delete(true, loose, "loose_bronze").await.0,
        StatusCode::NOT_FOUND
    );
}

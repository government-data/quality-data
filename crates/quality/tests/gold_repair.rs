//! A gold table Trino cannot read (2026-12-24: metadata stamped by a lake
//! machine's clock ~70 s behind): an install failing on it drops the
//! bucket's copy when it holds no row and queues the install again; a copy
//! holding rows is never touched, and the install is marked
//! `table_metadata_broken`.

use std::collections::BTreeMap;
use std::sync::Mutex;

use contracts::ModuleRegistry;
use quality::gold_repair::{gold_tables, sweep, Facts, Swept, TableFacts, BROKEN};
use quality::lake::TableCatalog;
use quality::module::QualityModule;
use quality_store::module_migrations::PgModuleMigrator;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

/// Each `bucket/table`'s facts in `quality_gold`; what was dropped.
#[derive(Default)]
struct Lake {
    facts: BTreeMap<String, Facts>,
    dropped: Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl TableCatalog for Lake {
    async fn ensure_namespace(&self, _: &str, _: &str) -> Result<(), String> {
        Ok(())
    }
    async fn tables(&self, _: &str, _: &str) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }
    async fn table_prefix(&self, _: &str, _: &str, _: &str) -> Result<Option<String>, String> {
        Ok(None)
    }
    async fn drop_table(&self, warehouse: &str, ns: &str, t: &str) -> Result<bool, String> {
        self.dropped
            .lock()
            .unwrap()
            .push(format!("{warehouse}/{ns}.{t}"));
        Ok(true)
    }
}

#[async_trait::async_trait]
impl TableFacts for Lake {
    async fn facts(&self, warehouse: &str, ns: &str, t: &str) -> Result<Option<Facts>, String> {
        assert_eq!(ns, "quality_gold");
        Ok(self.facts.get(&format!("{warehouse}/{t}")).copied())
    }
}

async fn db() -> testkit::TestDb {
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
    db
}

/// A failed install of `pw-flujo`'s layers, reported as on 2026-12-24.
async fn failed_install(pool: &PgPool) -> Uuid {
    let parameters = json!({ "version": "query-trino@0.2.2/x", "buckets": [
        { "bucket": "pw-flujo", "revision": 1 }
    ]});
    let job: Uuid = sqlx::query_scalar(
        "INSERT INTO quality.jobs (kind, parameters, state, error, finished_at)
         VALUES ('install', $1, 'failed', 'engine', now()) RETURNING id",
    )
    .bind(&parameters)
    .fetch_one(pool)
    .await
    .unwrap();
    let report = json!({ "state": "failed", "digest": "d", "error_class": "statement_failed",
    "statements": [
        { "id": "install_1", "state": "done" },
        { "id": "install_275", "state": "failed",
          "message": "Error processing metadata for table quality_gold.run_summary" }
    ]});
    sqlx::query(
        "INSERT INTO quality.job_reports (run, state, error_class, report, reported_by)
         VALUES ($1, 'failed', 'statement_failed', $2, 'runner')",
    )
    .bind(job.to_string())
    .bind(&report)
    .execute(pool)
    .await
    .unwrap();
    job
}

fn own() -> std::collections::BTreeSet<String> {
    gold_tables([
        "CREATE TABLE IF NOT EXISTS \"lake\".\"quality_gold\".\"run_summary\" (x INT)",
        "CREATE TABLE IF NOT EXISTS \"lake\".\"quality_gold\".\"rule_details\" (x INT)",
        "CREATE TABLE IF NOT EXISTS \"lake\".\"quality_gold\".\"job_counts\" (x INT)",
    ])
}

const BEHIND: i64 = 71_000;

#[tokio::test]
async fn an_empty_broken_copy_is_dropped_and_the_install_queued_again_once() {
    let db = db().await;
    let failed = failed_install(&db.pool).await;
    let mut lake = Lake::default();
    // Every table the install made in pw-flujo while the clock was behind.
    for t in ["run_summary", "rule_details"] {
        lake.facts.insert(
            format!("pw-flujo/{t}"),
            Facts {
                rows: Some(0),
                updated_behind_ms: BEHIND,
            },
        );
    }
    // Made before: reads well.
    lake.facts.insert(
        "pw-flujo/job_counts".into(),
        Facts {
            rows: Some(0),
            updated_behind_ms: 0,
        },
    );
    // qd-lake's copies read well: left.
    lake.facts.insert(
        "qd-lake/run_summary".into(),
        Facts {
            rows: Some(970),
            updated_behind_ms: 0,
        },
    );
    let swept = sweep(&db.pool, &lake, &own()).await.unwrap();
    let Swept::Remade {
        buckets, install, ..
    } = swept
    else {
        panic!("{swept:?}");
    };
    assert_eq!(buckets, ["pw-flujo/rule_details", "pw-flujo/run_summary"]);
    assert_eq!(
        lake.dropped.lock().unwrap().as_slice(),
        [
            "pw-flujo/quality_gold.rule_details",
            "pw-flujo/quality_gold.run_summary"
        ]
    );
    let install = install.expect("queued again");
    let (state, parameters): (String, serde_json::Value) =
        sqlx::query_as("SELECT state, parameters FROM quality.jobs WHERE id = $1")
            .bind(install)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(state, "queued");
    assert_eq!(
        parameters["buckets"][0]["bucket"], "pw-flujo",
        "the same layers"
    );
    assert_ne!(install, failed);
    // The new install is the newest: nothing more to do.
    assert_eq!(
        sweep(&db.pool, &lake, &own()).await.unwrap(),
        Swept::Nothing
    );
    assert_eq!(lake.dropped.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn a_broken_copy_holding_rows_is_never_touched_and_the_install_is_marked() {
    let db = db().await;
    let failed = failed_install(&db.pool).await;
    let mut lake = Lake::default();
    lake.facts.insert(
        "pw-flujo/run_summary".into(),
        Facts {
            rows: Some(12),
            updated_behind_ms: BEHIND,
        },
    );
    // An empty broken one beside it: not dropped either, one holds rows.
    lake.facts.insert(
        "pw-flujo/rule_details".into(),
        Facts {
            rows: Some(0),
            updated_behind_ms: BEHIND,
        },
    );
    let swept = sweep(&db.pool, &lake, &own()).await.unwrap();
    assert!(matches!(swept, Swept::Refused { .. }), "{swept:?}");
    assert!(lake.dropped.lock().unwrap().is_empty());
    let error: Option<String> = sqlx::query_scalar("SELECT error FROM quality.jobs WHERE id = $1")
        .bind(failed)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(error.as_deref(), Some(BROKEN));
    let installs: i64 =
        sqlx::query_scalar("SELECT count(*) FROM quality.jobs WHERE kind = 'install'")
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(installs, 1, "not queued again");
    // Marked: looked at once.
    assert_eq!(
        sweep(&db.pool, &lake, &own()).await.unwrap(),
        Swept::Nothing
    );
}

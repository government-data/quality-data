//! Quality's notifications in the bell (core decision 0113, slice 3) on an
//! ephemeral PostgreSQL, with a bell that keeps what it is told: a cut's
//! chain goes running step by step to done, the same state is not sent
//! twice, a failed call is sent again, and a release waiting for approval
//! is removed once approved. Synthetic names only.

use std::sync::Mutex;

use async_trait::async_trait;
use contracts::ModuleRegistry;
use quality::module::QualityModule;
use quality::notices::reconcile::{round, Bell, BellError};
use quality_store::module_migrations::PgModuleMigrator;
use serde_json::{json, Value};
use uuid::Uuid;

#[derive(Default)]
struct Kept {
    puts: Mutex<Vec<(String, Value)>>,
    removed: Mutex<Vec<String>>,
    down: Mutex<bool>,
    /// A core without "all of" audiences: refuses them.
    old_core: Mutex<bool>,
}

#[async_trait]
impl Bell for Kept {
    async fn put(&self, key: &str, body: &Value) -> Result<(), BellError> {
        if *self.down.lock().unwrap() {
            return Err(BellError::Down("no answer".into()));
        }
        if *self.old_core.lock().unwrap() && body["audience"].get("all").is_some() {
            return Err(BellError::Refused("body: invalid".into()));
        }
        self.puts
            .lock()
            .unwrap()
            .push((key.to_owned(), body.clone()));
        Ok(())
    }

    async fn remove(&self, key: &str) -> Result<(), BellError> {
        self.removed.lock().unwrap().push(key.to_owned());
        Ok(())
    }
}

impl Kept {
    fn last(&self, key: &str) -> Option<Value> {
        let puts = self.puts.lock().unwrap();
        puts.iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, b)| b.clone())
    }

    fn count(&self) -> usize {
        self.puts.lock().unwrap().len()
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

async fn exec(pool: &sqlx::PgPool, sql: &str) {
    sqlx::query(sql).execute(pool).await.unwrap();
}

/// A step's run of the cut pinned now, with its report when `done`.
async fn step(pool: &sqlx::PgPool, kind: &str, done: bool) {
    let run = Uuid::new_v4().to_string();
    let cut = (kind != "prepare").then_some("2026-12-24");
    sqlx::query(
        "INSERT INTO quality.job_bundles (run, kind, dataset, cut, digest, bundle, asked_by)
         VALUES ($1, $2, 'loans', $3::date, 'd', 'b', 'w')",
    )
    .bind(&run)
    .bind(kind)
    .bind(cut)
    .execute(pool)
    .await
    .unwrap();
    if done {
        sqlx::query(
            "INSERT INTO quality.job_reports (run, state, report, reported_by)
             VALUES ($1, 'done', '{}', 'w')",
        )
        .bind(&run)
        .execute(pool)
        .await
        .unwrap();
    }
}

const KEY: &str = "quality:cut:loans:2026-12-24";

// One cut followed from its opening to its end, as one story.
#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn a_cut_goes_running_step_by_step_then_done() {
    let db = db().await;
    let pool = &db.pool;
    let bell = Kept::default();
    let job = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO quality.jobs (id, kind, dataset, state) VALUES ($1, 'extract', 'loans', 'queued')",
    )
    .bind(job)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO quality.cuts (dataset, cut, state, extract_job, due_at, fired_at)
         VALUES ('loans', '2026-12-24', 'extracting', $1, now(), now() - interval '1 minute')",
    )
    .bind(job)
    .execute(pool)
    .await
    .unwrap();

    // Opened, waiting for the cut its rules read: no step yet.
    quality::notices::read::note_wait(
        pool,
        "loans",
        "2026-12-24".parse().unwrap(),
        "waits_for_reference",
        Some("branches"),
        None,
    )
    .await
    .unwrap();
    round(pool, &bell).await.unwrap();
    let b = bell.last(KEY).unwrap();
    assert_eq!(b["state"], "running");
    assert_eq!(
        b["progress"]["stage"]["es"],
        "Esperando el corte de hoy de branches"
    );
    assert!(b["progress"].get("step").is_none());
    assert_eq!(
        b["audience"],
        json!({"action": "quality:ViewPipelines", "resource": "pipeline/loans"})
    );

    // Its chain starts with four stages.
    let steps = json!({ "steps": [
        {"kind": "catalog", "parameters": {}}, {"kind": "prepare", "parameters": {}},
        {"kind": "extract", "parameters": {}}, {"kind": "derive", "parameters": {}},
        {"kind": "evaluate", "parameters": {}}]});
    sqlx::query("INSERT INTO quality.chain_starts (job, chain_id, steps) VALUES ($1, 'c1', $2)")
        .bind(job)
        .bind(&steps)
        .execute(pool)
        .await
        .unwrap();
    quality::notices::read::clear_wait(pool, "loans", "2026-12-24".parse().unwrap())
        .await
        .unwrap();
    round(pool, &bell).await.unwrap();
    let b = bell.last(KEY).unwrap();
    assert_eq!(
        (
            b["progress"]["step"].clone(),
            b["progress"]["steps"].clone()
        ),
        (json!(1), json!(4))
    );
    assert_eq!(b["progress"]["stage"]["en"], "Preparing");

    // Nothing changed: nothing sent.
    let before = bell.count();
    let r = round(pool, &bell).await.unwrap();
    assert_eq!((r.sent, bell.count()), (0, before));

    step(pool, "prepare", true).await;
    round(pool, &bell).await.unwrap();
    assert_eq!(bell.last(KEY).unwrap()["progress"]["step"], 2);

    // The core does not answer: told again at the next round.
    step(pool, "extract", true).await;
    step(pool, "derive", false).await;
    *bell.down.lock().unwrap() = true;
    let r = round(pool, &bell).await.unwrap();
    assert_eq!(r.failed, 1);
    *bell.down.lock().unwrap() = false;
    round(pool, &bell).await.unwrap();
    let b = bell.last(KEY).unwrap();
    assert_eq!(b["progress"]["step"], 3);
    assert_eq!(b["progress"]["stage"]["es"], "Derivando (silver)");

    step(pool, "evaluate", false).await;
    round(pool, &bell).await.unwrap();
    assert_eq!(bell.last(KEY).unwrap()["progress"]["step"], 4);

    // Evaluated: done, with its records and rules.
    exec(pool, "UPDATE quality.cuts SET state = 'done'").await;
    sqlx::query(
        "INSERT INTO quality.run_summary (dataset, cut, job_id, records, duration_ms, rules_commit)
         VALUES ('loans', '2026-12-24', $1, 970, 10, 'c')",
    )
    .bind(job)
    .execute(pool)
    .await
    .unwrap();
    exec(
        pool,
        "INSERT INTO quality.rule_results (dataset, cut, rule, applies, failures) VALUES
         ('loans', '2026-12-24', 'r1', 970, 0), ('loans', '2026-12-24', 'r2', 970, 7)",
    )
    .await;
    round(pool, &bell).await.unwrap();
    let b = bell.last(KEY).unwrap();
    assert_eq!(b["state"], "done");
    assert!(b.get("progress").is_none());
    assert!(b["detail"]["es"]
        .as_str()
        .unwrap()
        .starts_with("Registros evaluados: 970. Reglas con hallazgos: 1 de 2; hallazgos: 7."));
    // Finished and told: not read nor sent again.
    let before = bell.count();
    round(pool, &bell).await.unwrap();
    assert_eq!(bell.count(), before);
}

#[tokio::test]
async fn a_release_waiting_is_removed_once_approved() {
    let db = db().await;
    let pool = &db.pool;
    let bell = Kept::default();
    exec(
        pool,
        "INSERT INTO quality.configuration_releases
            (version, sha256, repository, source_tag, source_commit, operator, state, datasets)
         VALUES ('0.1.3', 's', 'r', 'v0.1.3', 'c', 'o', 'pending_approval', '{loans}')",
    )
    .await;
    round(pool, &bell).await.unwrap();
    let b = bell.last("quality:config-release:0.1.3").unwrap();
    assert_eq!(b["state"], "notice");
    assert_eq!(b["audience"]["resource"], "catalog/loans");
    exec(
        pool,
        "UPDATE quality.configuration_releases SET state = 'applied'",
    )
    .await;
    round(pool, &bell).await.unwrap();
    assert_eq!(
        *bell.removed.lock().unwrap(),
        vec!["quality:config-release:0.1.3".to_owned()]
    );
    // Removed once.
    round(pool, &bell).await.unwrap();
    assert_eq!(bell.removed.lock().unwrap().len(), 1);
}

/// Two sources on one engine are told to whoever may manage both; a core
/// without "all of" audiences gets whoever manages every source, once.
#[tokio::test]
async fn a_pair_on_one_engine_is_for_whoever_manages_both() {
    let db = db().await;
    let pool = &db.pool;
    exec(
        pool,
        "INSERT INTO quality.sources (name, driver, fields, secrets) VALUES
           ('sqlserver', 'sqlserver', '{}', ''), ('agencias', 'sqlserver', '{}', '')",
    )
    .await;
    exec(
        pool,
        "INSERT INTO quality.source_engines (source, engine_id, label) VALUES
           ('sqlserver', 'srv01|srv01|', 'SRV01'), ('agencias', 'srv01|srv01|', 'SRV01')",
    )
    .await;
    let key = "quality:same-engine:agencias:sqlserver";
    let bell = Kept::default();
    round(pool, &bell).await.unwrap();
    let body = bell.last(key).unwrap();
    assert_eq!(
        body["audience"],
        json!({"all": [
            {"action": "quality:ManageSources", "resource": "source/agencias"},
            {"action": "quality:ManageSources", "resource": "source/sqlserver"}
        ]})
    );
    let old = Kept::default();
    *old.old_core.lock().unwrap() = true;
    exec(pool, "DELETE FROM quality.notifications_sent").await;
    let done = round(pool, &old).await.unwrap();
    assert_eq!(done.failed, 0);
    assert_eq!(
        old.last(key).unwrap()["audience"],
        json!({"action": "quality:ManageSources", "resource": "source/*"})
    );
    let n = old.count();
    round(pool, &old).await.unwrap();
    assert_eq!(old.count(), n, "not sent again");
}

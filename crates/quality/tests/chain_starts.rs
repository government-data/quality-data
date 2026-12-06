//! The cuts a person opens, handed to the orchestrator as their chains
//! (decision 0090, ruling 120): _Run now_ and a map's first cut open a cut
//! with no schedule; its chain is prepare, extract and evaluate, as a
//! schedule's fire answers it, started once. A schedule's cut is the
//! orchestrator's own fire and is not handed over.

use std::sync::Mutex;

use chrono::{TimeZone, Utc};
use contracts::ModuleRegistry;
use quality::catalog::{Catalog, CatalogSnapshot, DatasetMapping};
use quality::chain_starts::{hand_over, Chains};
use quality::firing::{open_cut, CutRequest};
use quality::module::QualityModule;
use quality::schedule::Rerun;
use quality::schedules_api::Step;
use quality_store::module_migrations::PgModuleMigrator;
use serde_json::{json, Value};
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use uuid::Uuid;

/// Has `loans`, read from a source.
struct Loans;
#[async_trait::async_trait]
impl Catalog for Loans {
    async fn snapshot(&self, dataset: &str) -> Result<Option<CatalogSnapshot>, String> {
        if dataset != "loans" {
            return Ok(None);
        }
        Ok(Some(CatalogSnapshot {
            commit: "c1".into(),
            mapping: "dataset: loans\nsource: loans\nfrom: { source: core, table: public.loans }\nkey: [Id]\nfields:\n  Id: { column: loan_id, type: text }\n".into(),
            others: Vec::new(),
            rules: Vec::new(),
        }))
    }
    async fn mappings(&self) -> Result<Vec<DatasetMapping>, String> {
        Ok(Vec::new())
    }
}

/// What the orchestrator was asked to start: each job and its steps.
#[derive(Default)]
struct Started(Mutex<Vec<(Uuid, Vec<Value>)>>);
#[async_trait::async_trait]
impl Chains for Started {
    async fn start(&self, job: Uuid, steps: &[Step]) -> Result<String, String> {
        let steps = steps
            .iter()
            .map(|s| serde_json::to_value(s).unwrap())
            .collect();
        self.0.lock().unwrap().push((job, steps));
        Ok(format!("chain-{job}"))
    }
}

async fn app() -> (testkit::TestDb, PgPool) {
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
        "ALTER TABLE quality.jobs OWNER TO app",
        "ALTER TABLE quality.schedules OWNER TO app",
        "ALTER TABLE quality.cuts OWNER TO app",
        "ALTER TABLE quality.chain_starts OWNER TO app",
        "ALTER TABLE quality.sources OWNER TO app",
        "ALTER TABLE quality.source_catalogs OWNER TO app",
    ] {
        sqlx::query(sql).execute(&db.pool).await.unwrap();
    }
    let app = PgPoolOptions::new()
        .max_connections(4)
        .connect_with(options)
        .await
        .unwrap();
    (db, app)
}

/// Opens `dataset`'s cut of 16 October 2026, by `schedule` or by a person.
async fn open(app: &PgPool, dataset: &str, schedule: Option<Uuid>) -> Uuid {
    let request = CutRequest {
        dataset,
        date: Utc
            .with_ymd_and_hms(2026, 10, 16, 0, 0, 0)
            .unwrap()
            .date_naive(),
        rerun: Rerun::Block,
        schedule,
        requested_by: None,
        due_at: Utc::now(),
    };
    let mut tx = app.begin().await.unwrap();
    let (_, _, job) = open_cut(&mut tx, &request).await.unwrap();
    tx.commit().await.unwrap();
    job.unwrap()
}

#[tokio::test]
async fn a_cut_a_person_opened_starts_its_chain_once_and_a_schedules_does_not() {
    let (_db, app) = app().await;
    let schedule: Uuid = sqlx::query_scalar(
        "INSERT INTO quality.schedules (cron, fires, dataset, rerun, next_fire_at)
         VALUES ('0 6 * * *', 'cut', 'cards', 'block', now()) RETURNING id",
    )
    .fetch_one(&app)
    .await
    .unwrap();
    let by_hand = open(&app, "loans", None).await;
    open(&app, "cards", Some(schedule)).await;

    let chains = Started::default();
    assert_eq!(
        hand_over(&app, &chains, None).await.unwrap(),
        0,
        "no catalog"
    );
    assert_eq!(hand_over(&app, &chains, Some(&Loans)).await.unwrap(), 1);
    assert_eq!(
        hand_over(&app, &chains, Some(&Loans)).await.unwrap(),
        0,
        "once"
    );

    let started = chains.0.lock().unwrap();
    let (job, steps) = &started[0];
    assert_eq!(*job, by_hand);
    let kinds: Vec<&str> = steps.iter().map(|s| s["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["prepare", "extract", "derive", "evaluate"]);
    // The load is the extract run's id (ruling 67): no core job in its
    // parameters, which the job runner would refuse.
    assert_eq!(
        steps[1]["parameters"],
        json!({ "dataset": "loans", "cut": "2026-10-16" })
    );
    assert_eq!(steps[0]["setup"]["key"], "dataset:loans");
}

/// The ruling of 2026-12-01 on gap A: a source's listing runs after its
/// catalog is made as saved (a `catalog` setup step keyed by the source),
/// and a deleted source's `catalog` job, which only drops it, is a chain
/// of its own.
#[tokio::test]
async fn a_listing_makes_its_sources_catalog_first_and_a_drop_is_its_own() {
    let (_db, app) = app().await;
    sqlx::query(
        "INSERT INTO quality.sources (name, driver, fields, secrets) VALUES ('core', 'postgres', \
         '{\"host\": \"db\", \"database\": \"core\"}', 'sealed')",
    )
    .execute(&app)
    .await
    .unwrap();
    let mut tx = app.begin().await.unwrap();
    let listing = quality::source_tables::queue(&mut tx, "core")
        .await
        .unwrap();
    let drop = quality::source_catalog::queue(&mut tx, "gone")
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let chains = Started::default();
    assert_eq!(hand_over(&app, &chains, None).await.unwrap(), 2);
    let wanted = quality::source_catalog::wanted(&app, "core")
        .await
        .unwrap()
        .unwrap();
    let gone = quality::source_catalog::wanted(&app, "gone").await.unwrap();
    assert!(gone.is_none());
    let started = chains.0.lock().unwrap().clone();
    let steps_of = |job: Uuid| &started.iter().find(|(j, _)| *j == job).unwrap().1;
    let first = steps_of(listing);
    let kinds: Vec<&str> = first.iter().map(|s| s["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["catalog", "tables"]);
    assert_eq!(first[0]["parameters"], json!({ "source": "core" }));
    assert_eq!(first[0]["setup"]["key"], "source:core");
    assert_eq!(wanted.connection_url, "jdbc:postgresql://db:5432/core");
    assert_eq!(first[0]["setup"]["fingerprint"], wanted.fingerprint);
    let dropped = steps_of(drop);
    assert_eq!(dropped.len(), 1);
    assert_eq!(dropped[0]["kind"], "catalog");
    assert!(dropped[0].get("setup").is_none());
}

/// A cut opened right after its source changed reads the source as saved:
/// its chain makes the source's catalog first (a setup the orchestrator
/// skips while the catalog is the one it last made).
#[tokio::test]
async fn a_cut_a_person_opened_makes_its_sources_catalog_first() {
    let (_db, app) = app().await;
    sqlx::query(
        "INSERT INTO quality.sources (name, driver, fields, secrets) VALUES ('core', 'postgres', \
         '{\"host\": \"new-db\", \"database\": \"core\"}', 'sealed')",
    )
    .execute(&app)
    .await
    .unwrap();
    open(&app, "loans", None).await;

    let chains = Started::default();
    assert_eq!(hand_over(&app, &chains, Some(&Loans)).await.unwrap(), 1);
    let wanted = quality::source_catalog::wanted(&app, "core")
        .await
        .unwrap()
        .unwrap();
    let started = chains.0.lock().unwrap();
    let steps = &started[0].1;
    let kinds: Vec<&str> = steps.iter().map(|s| s["kind"].as_str().unwrap()).collect();
    assert_eq!(
        kinds,
        ["catalog", "prepare", "extract", "derive", "evaluate"]
    );
    assert_eq!(steps[0]["parameters"], json!({ "source": "core" }));
    assert_eq!(steps[0]["setup"]["key"], "source:core");
    assert_eq!(steps[0]["setup"]["fingerprint"], wanted.fingerprint);
    assert_eq!(wanted.connection_url, "jdbc:postgresql://new-db:5432/core");
}

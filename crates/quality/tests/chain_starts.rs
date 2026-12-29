//! The cuts a person opens, handed to the orchestrator as their chains
//! (decision 0090, ruling 120): _Run now_ and a map's first cut open a cut
//! with no schedule; its chain is prepare, extract and evaluate, as a
//! schedule's fire answers it, started once. A schedule's cut is the
//! orchestrator's own fire and is not handed over.

use std::sync::Mutex;

use chrono::{TimeZone, Utc};
use contracts::ModuleRegistry;
use quality::catalog::{Catalog, CatalogSnapshot, DatasetMapping, RulesSource};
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

/// Has `loans`, read from a source, whose rules read `groups`.
struct Referring;
#[async_trait::async_trait]
impl Catalog for Referring {
    async fn snapshot(&self, dataset: &str) -> Result<Option<CatalogSnapshot>, String> {
        if dataset == "groups" {
            return Ok(Some(CatalogSnapshot {
                commit: "c1".into(),
                mapping: "dataset: groups\nsource: groups\nfields:\n  Code: { column: code, type: text }\n".into(),
                others: Vec::new(),
                rules: Vec::new(),
            }));
        }
        let Some(mut s) = Loans.snapshot(dataset).await? else {
            return Ok(None);
        };
        s.rules = vec![RulesSource {
            file: "r.yaml".into(),
            yaml: "dataset: loans\nreferences:\n  o: { dataset: groups, key: Code }\nrules: []\n"
                .into(),
        }];
        s.others = vec![DatasetMapping {
            dataset: "groups".into(),
            yaml:
                "dataset: groups\nsource: groups\nfields:\n  Code: { column: code, type: text }\n"
                    .into(),
        }];
        Ok(Some(s))
    }
    async fn mappings(&self) -> Result<Vec<DatasetMapping>, String> {
        Ok(Vec::new())
    }
}

/// Has `loans` in the layers bucket `datos-a`.
struct Bucketed;
#[async_trait::async_trait]
impl Catalog for Bucketed {
    async fn snapshot(&self, dataset: &str) -> Result<Option<CatalogSnapshot>, String> {
        let Some(mut s) = Loans.snapshot(dataset).await? else {
            return Ok(None);
        };
        s.mapping = s
            .mapping
            .replace("key: [Id]\n", "key: [Id]\nbucket: datos-a\n");
        Ok(Some(s))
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
    async fn start(
        &self,
        job: Uuid,
        steps: &[Step],
        _task: Option<&quality::chain_starts::ChainTask>,
    ) -> Result<String, String> {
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
        "ALTER TABLE quality.cut_waits OWNER TO app",
        "ALTER TABLE quality.chain_starts OWNER TO app",
        "ALTER TABLE quality.sources OWNER TO app",
        "ALTER TABLE quality.source_engines OWNER TO app",
        "ALTER TABLE quality.source_deletions OWNER TO app",
        "ALTER TABLE quality.source_catalogs OWNER TO app",
        "ALTER TABLE quality.job_bundles OWNER TO app",
        "ALTER TABLE quality.job_reports OWNER TO app",
        "ALTER TABLE quality.dataset_buckets OWNER TO app",
    ] {
        sqlx::query(sql).execute(&db.pool).await.unwrap();
    }
    let app = PgPoolOptions::new()
        .max_connections(4)
        .connect_with(options)
        .await
        .unwrap();
    set_gold(&app, true).await;
    (db, app)
}

/// Gold installed (an install job done) or not.
async fn set_gold(app: &PgPool, installed: bool) {
    let sql = if installed {
        "INSERT INTO quality.jobs (kind, parameters, state) VALUES ('install', '{}', 'done')"
    } else {
        "DELETE FROM quality.jobs WHERE kind = 'install'"
    };
    sqlx::query(sql).execute(app).await.unwrap();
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

/// Two listings of one source never run at once: each remakes the
/// source's catalog first, which dropped it under the other's statements.
/// The later waits until the earlier is done; another source's does not.
#[tokio::test]
async fn a_sources_listings_go_one_at_a_time() {
    let (_db, app) = app().await;
    for name in ["core", "other"] {
        sqlx::query(&format!(
            "INSERT INTO quality.sources (name, driver, fields, secrets) VALUES ('{name}', \
             'postgres', '{{\"host\": \"db\", \"database\": \"{name}\"}}', 'sealed')"
        ))
        .execute(&app)
        .await
        .unwrap();
    }
    let mut tx = app.begin().await.unwrap();
    let first = quality::source_tables::queue(&mut tx, "core")
        .await
        .unwrap();
    let second = quality::source_tables::queue(&mut tx, "core")
        .await
        .unwrap();
    let other = quality::source_tables::queue(&mut tx, "other")
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let chains = Started::default();
    assert_eq!(hand_over(&app, &chains, None).await.unwrap(), 2);
    let handed =
        |c: &Started| -> Vec<Uuid> { c.0.lock().unwrap().iter().map(|(j, _)| *j).collect() };
    let started = handed(&chains);
    assert!(
        started.contains(&first) && started.contains(&other),
        "{started:?}"
    );
    assert!(!started.contains(&second));
    // Asked again while the first runs: still waits.
    sqlx::query("UPDATE quality.jobs SET state = 'running' WHERE id = $1")
        .bind(first)
        .execute(&app)
        .await
        .unwrap();
    assert_eq!(hand_over(&app, &chains, None).await.unwrap(), 0);
    // The first done: the second goes.
    sqlx::query("UPDATE quality.jobs SET state = 'done' WHERE id = $1")
        .bind(first)
        .execute(&app)
        .await
        .unwrap();
    assert_eq!(hand_over(&app, &chains, None).await.unwrap(), 1);
    assert!(handed(&chains).contains(&second));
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

/// A cut a person opened waits, before its chain starts, for its source's
/// listing under way and for the day's cut of a dataset its rules read to
/// have its silver; past the longest wait it starts anyway.
#[tokio::test]
async fn a_cut_a_person_opened_waits_for_gold_its_listing_and_its_references() {
    let (_db, app) = app().await;
    sqlx::query(
        "INSERT INTO quality.sources (name, driver, fields, secrets) VALUES ('core', 'postgres', \
         '{\"host\": \"db\", \"database\": \"core\"}', 'sealed')",
    )
    .execute(&app)
    .await
    .unwrap();
    let listing: Uuid = sqlx::query_scalar(
        "INSERT INTO quality.jobs (kind, parameters) VALUES ('tables', '{\"source\": \"core\"}')
         RETURNING id",
    )
    .fetch_one(&app)
    .await
    .unwrap();
    let job = open(&app, "loans", None).await;
    let groups = open(&app, "groups", None).await;
    let chains = Started::default();
    let started = |chains: &Started| {
        chains
            .0
            .lock()
            .unwrap()
            .iter()
            .filter(|(j, _)| *j == job)
            .count()
    };
    set_gold(&app, false).await;
    hand_over(&app, &chains, Some(&Referring)).await.unwrap();
    assert_eq!(started(&chains), 0, "gold is not installed");

    set_gold(&app, true).await;
    hand_over(&app, &chains, Some(&Referring)).await.unwrap();
    assert_eq!(started(&chains), 0, "the source is being listed");

    sqlx::query("UPDATE quality.jobs SET state = 'done' WHERE id = $1")
        .bind(listing)
        .execute(&app)
        .await
        .unwrap();
    hand_over(&app, &chains, Some(&Referring)).await.unwrap();
    assert_eq!(started(&chains), 0, "groups' cut has no silver yet");

    let derive = Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO quality.job_bundles (run, kind, dataset, cut, digest, bundle, asked_by)
         VALUES ($1, 'derive', 'groups', DATE '2026-10-16', 'd', 'b', 'runner')",
    )
    .bind(&derive)
    .execute(&app)
    .await
    .unwrap();
    sqlx::query("INSERT INTO quality.job_reports (run, state, report, reported_by) VALUES ($1, 'done', '{}', 'runner')")
        .bind(&derive)
        .execute(&app)
        .await
        .unwrap();
    hand_over(&app, &chains, Some(&Referring)).await.unwrap();
    assert_eq!(started(&chains), 1, "groups' silver is there");
    let _ = groups;
}

/// A cut opened right after its mapping's bucket was marked for layers
/// waits for gold's install that makes the bucket's catalogs, instead of
/// failing `bucket_not_layers` at its prepare; past its wait it starts.
#[tokio::test]
async fn a_cut_in_a_new_layers_bucket_waits_for_its_install() {
    let (_db, app) = app().await;
    let job = open(&app, "loans", None).await;
    let chains = Started::default();
    let started = |chains: &Started| chains.0.lock().unwrap().iter().any(|(j, _)| *j == job);
    hand_over(&app, &chains, Some(&Bucketed)).await.unwrap();
    assert!(!started(&chains), "no install made datos-a's catalogs yet");

    sqlx::query(
        "INSERT INTO quality.jobs (kind, parameters, state) VALUES ('install', \
         '{\"buckets\": [{\"bucket\": \"datos-a\", \"revision\": 1}], \"catalogs\": \"c\"}', 'done')",
    )
    .execute(&app)
    .await
    .unwrap();
    hand_over(&app, &chains, Some(&Bucketed)).await.unwrap();
    assert!(started(&chains), "the install made datos-a's catalogs");
}

#[tokio::test]
async fn a_cut_in_a_bucket_no_install_makes_starts_after_its_wait() {
    let (_db, app) = app().await;
    let job = open(&app, "loans", None).await;
    let chains = Started::default();
    hand_over(&app, &chains, Some(&Bucketed)).await.unwrap();
    assert!(chains.0.lock().unwrap().iter().all(|(j, _)| *j != job));
    sqlx::query("UPDATE quality.jobs SET created_at = now() - interval '16 minutes' WHERE id = $1")
        .bind(job)
        .execute(&app)
        .await
        .unwrap();
    hand_over(&app, &chains, Some(&Bucketed)).await.unwrap();
    assert!(
        chains.0.lock().unwrap().iter().any(|(j, _)| *j == job),
        "its prepare says bucket_not_layers"
    );
}

#[tokio::test]
async fn a_cut_that_waited_too_long_starts_anyway() {
    let (_db, app) = app().await;
    let job = open(&app, "loans", None).await;
    open(&app, "groups", None).await;
    let chains = Started::default();
    hand_over(&app, &chains, Some(&Referring)).await.unwrap();
    assert!(chains.0.lock().unwrap().iter().all(|(j, _)| *j != job));
    sqlx::query(
        "UPDATE quality.jobs SET created_at = now() - interval '6 hours 30 minutes' WHERE id = $1",
    )
    .bind(job)
    .execute(&app)
    .await
    .unwrap();
    hand_over(&app, &chains, Some(&Referring)).await.unwrap();
    assert!(chains.0.lock().unwrap().iter().any(|(j, _)| *j == job));
}

/// A cut a person opened whose referenced dataset has no cut of that day,
/// and none scheduled, waits for one to be opened (the order the rules
/// declare is kept, 2026-12-28), and starts once it has its silver; with
/// none by the longest wait it starts anyway and its evaluate says why.
#[tokio::test]
async fn a_cut_waits_for_a_reference_no_one_opened_yet() {
    let (_db, app) = app().await;
    let job = open(&app, "loans", None).await;
    let chains = Started::default();
    let started = |chains: &Started| chains.0.lock().unwrap().iter().any(|(j, _)| *j == job);
    hand_over(&app, &chains, Some(&Referring)).await.unwrap();
    assert!(!started(&chains), "groups has no cut that day: it waits");
    let (reason, subject): (String, Option<String>) =
        sqlx::query_as("SELECT reason, subject FROM quality.cut_waits WHERE dataset = 'loans'")
            .fetch_one(&app)
            .await
            .unwrap();
    assert_eq!(
        (reason.as_str(), subject.as_deref()),
        ("waits_for_reference", Some("groups"))
    );

    // A person opens groups' cut: still waiting until its silver.
    open(&app, "groups", None).await;
    hand_over(&app, &chains, Some(&Referring)).await.unwrap();
    assert!(!started(&chains), "groups' cut has no silver yet");

    // Past the longest wait it starts anyway.
    sqlx::query(
        "UPDATE quality.jobs SET created_at = now() - interval '6 hours 30 minutes' WHERE id = $1",
    )
    .bind(job)
    .execute(&app)
    .await
    .unwrap();
    hand_over(&app, &chains, Some(&Referring)).await.unwrap();
    assert!(started(&chains));
}

/// A dataset's dashboard switch (decision 0111, point 5) converges: saves
/// in a row make one job until it reads the mapping, the job reads the
/// switch when compiled, a save after that read queues another, and the
/// orchestrator gets one per dataset at a time, the older first.
#[tokio::test]
async fn dataset_dashboard_jobs_go_one_per_dataset_and_read_the_mapping_when_compiled() {
    use quality::map_form::dashboard::{after_evaluate, read_for, sync};
    let (_db, app) = app().await;
    let first = sync(&app, "loans").await.unwrap().expect("queued");
    assert_eq!(
        sync(&app, "loans").await.unwrap(),
        None,
        "one until it reads"
    );

    let chains = Started::default();
    assert_eq!(hand_over(&app, &chains, Some(&Loans)).await.unwrap(), 1);
    // Read when compiled: the mapping has no switch, so on.
    let read = read_for(&app, &Loans, &first.to_string(), "loans")
        .await
        .unwrap()
        .unwrap();
    assert!(read.shown);
    assert_eq!(read.title, "Quality · loans");

    // A save after the read: another job, held while the first runs.
    let second = sync(&app, "loans").await.unwrap().expect("queued again");
    let other = sync(&app, "cards").await.unwrap().expect("another dataset");
    assert_eq!(
        hand_over(&app, &chains, Some(&Loans)).await.unwrap(),
        1,
        "only the other dataset's"
    );
    assert_eq!(chains.0.lock().unwrap().last().unwrap().0, other);
    sqlx::query("UPDATE quality.jobs SET state = 'done' WHERE id = $1")
        .bind(first)
        .execute(&app)
        .await
        .unwrap();
    assert_eq!(hand_over(&app, &chains, Some(&Loans)).await.unwrap(), 1);
    assert_eq!(chains.0.lock().unwrap().last().unwrap().0, second);

    // After an evaluation: nothing while the newest job will write the
    // mapping's value; again once it failed.
    let count = || async {
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM quality.jobs WHERE kind = 'dataset_dashboard' AND dataset = 'loans'",
        )
        .fetch_one(&app)
        .await
        .unwrap()
    };
    after_evaluate(&app, &Loans, "loans").await.unwrap();
    assert_eq!(count().await, 2, "the newest has not read yet");
    read_for(&app, &Loans, &second.to_string(), "loans")
        .await
        .unwrap();
    sqlx::query("UPDATE quality.jobs SET state = 'done' WHERE id = $1")
        .bind(second)
        .execute(&app)
        .await
        .unwrap();
    after_evaluate(&app, &Loans, "loans").await.unwrap();
    assert_eq!(count().await, 2, "it wrote what the mapping says");
    sqlx::query("UPDATE quality.jobs SET state = 'failed' WHERE id = $1")
        .bind(second)
        .execute(&app)
        .await
        .unwrap();
    after_evaluate(&app, &Loans, "loans").await.unwrap();
    assert_eq!(count().await, 3, "it failed: written again");
}

/// A map (or a records page) reads its source's last listing when its
/// bundle compiles: asked while a listing of that source is queued or
/// running, it waits for it (2026-12-24: a map asked right after a files
/// layout was saved failed `table_not_listed`); another source's listing
/// does not hold it.
#[tokio::test]
async fn a_map_waits_for_its_sources_listing() {
    let (_db, app) = app().await;
    sqlx::query(
        "INSERT INTO quality.sources (name, driver, fields, secrets) VALUES ('core', \
         'postgres', '{\"host\": \"db\", \"database\": \"core\"}', 'sealed')",
    )
    .execute(&app)
    .await
    .unwrap();
    let mut tx = app.begin().await.unwrap();
    let listing = quality::source_tables::queue(&mut tx, "core")
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let queue = |kind: &'static str, dataset: Option<&'static str>, source: &'static str| {
        let app = app.clone();
        async move {
            sqlx::query_scalar::<_, Uuid>(
                "INSERT INTO quality.jobs (kind, dataset, parameters) VALUES ($1, $2, $3) RETURNING id",
            )
            .bind(kind)
            .bind(dataset)
            .bind(json!({ "source": source, "table": "public.loans" }))
            .fetch_one(&app)
            .await
            .unwrap()
        }
    };
    let map = queue("map", Some("loans"), "core").await;
    let records = queue("records", None, "core").await;
    let elsewhere = queue("map", Some("other_loans"), "other").await;

    let chains = Started::default();
    let handed =
        |c: &Started| -> Vec<Uuid> { c.0.lock().unwrap().iter().map(|(j, _)| *j).collect() };
    hand_over(&app, &chains, None).await.unwrap();
    let started = handed(&chains);
    assert!(
        started.contains(&listing) && started.contains(&elsewhere),
        "{started:?}"
    );
    assert!(
        !started.contains(&map) && !started.contains(&records),
        "{started:?}"
    );
    // Running: still waits.
    sqlx::query("UPDATE quality.jobs SET state = 'running' WHERE id = $1")
        .bind(listing)
        .execute(&app)
        .await
        .unwrap();
    hand_over(&app, &chains, None).await.unwrap();
    assert!(!handed(&chains).contains(&map));
    // Listed: both go.
    sqlx::query("UPDATE quality.jobs SET state = 'done' WHERE id = $1")
        .bind(listing)
        .execute(&app)
        .await
        .unwrap();
    assert_eq!(hand_over(&app, &chains, None).await.unwrap(), 2);
    let started = handed(&chains);
    assert!(started.contains(&map) && started.contains(&records));
}

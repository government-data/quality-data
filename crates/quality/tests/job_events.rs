//! A job's state from the orchestrator's events (decision 0090, ruling 99)
//! on an ephemeral PostgreSQL: running at its chain's first run, done or
//! failed at its chain's end (the last wins), an operator's job untouched,
//! and the core's cursor that never goes back. Synthetic ids only.

use contracts::ModuleRegistry;
use quality::job_events::{
    apply, confirm, cursor, parse, settle_ended, CHAIN_FINISHED, RUN_STARTED, VERSION,
};
use quality::module::QualityModule;
use quality_store::module_migrations::PgModuleMigrator;
use serde_json::json;
use sqlx::postgres::PgPoolOptions;
use uuid::Uuid;

async fn app() -> (testkit::TestDb, sqlx::PgPool) {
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
        "ALTER TABLE quality.chain_starts OWNER TO app",
        "ALTER TABLE quality.event_cursors OWNER TO app",
        "ALTER TABLE quality.schedules OWNER TO app",
        "ALTER TABLE quality.schedule_fires OWNER TO app",
        "ALTER TABLE quality.cuts OWNER TO app",
        "ALTER TABLE quality.bundle_refusals OWNER TO app",
        "ALTER TABLE quality.job_reports OWNER TO app",
        // A chain's cause also reads its runs' ends kept from the events.
        "GRANT SELECT ON quality.received_events TO app",
    ] {
        sqlx::query(sql).execute(&db.pool).await.unwrap();
    }
    let app = PgPoolOptions::new()
        .max_connections(2)
        .connect_with(options)
        .await
        .unwrap();
    (db, app)
}

async fn job(app: &sqlx::PgPool, kind: &str, dataset: Option<&str>) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO quality.jobs (kind, dataset, parameters) VALUES ($1, $2, '{}') RETURNING id",
    )
    .bind(kind)
    .bind(dataset)
    .fetch_one(app)
    .await
    .unwrap()
}

async fn state(app: &sqlx::PgPool, id: Uuid) -> (String, Option<String>) {
    sqlx::query_as("SELECT state, error FROM quality.jobs WHERE id = $1")
        .bind(id)
        .fetch_one(app)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_jobs_chain_moves_it_to_running_then_its_last_end() {
    let (_db, app) = app().await;
    let records = job(&app, "records", None).await;
    let evaluate = job(&app, "evaluate", Some("loans")).await;
    for (id, chain) in [(records, "chain-1"), (evaluate, "chain-2")] {
        sqlx::query("INSERT INTO quality.chain_starts (job, chain_id) VALUES ($1, $2)")
            .bind(id)
            .bind(chain)
            .execute(&app)
            .await
            .unwrap();
    }
    let started = |chain: &str| parse(RUN_STARTED, &json!({ "run_id": "r", "chain_id": chain }));
    let finished = |id: Uuid, s: &str| {
        parse(
            CHAIN_FINISHED,
            &json!({ "chain_id": "c", "state": s, "origin": format!("core-job:{id}") }),
        )
    };
    assert!(apply(&app, &started("chain-1").unwrap()).await.unwrap());
    assert_eq!(state(&app, records).await, ("running".into(), None));
    assert!(
        !apply(&app, &started("chain-1").unwrap()).await.unwrap(),
        "twice"
    );
    assert!(!apply(&app, &started("chain-2").unwrap()).await.unwrap());
    assert_eq!(
        state(&app, evaluate).await.0,
        "queued",
        "the operator's own"
    );

    apply(&app, &finished(records, "failed").unwrap())
        .await
        .unwrap();
    assert_eq!(
        state(&app, records).await,
        ("failed".into(), Some("engine".into()))
    );
    // A later start of a repeated run does not reopen it.
    assert!(!apply(&app, &started("chain-1").unwrap()).await.unwrap());
    apply(&app, &finished(records, "succeeded").unwrap())
        .await
        .unwrap();
    assert_eq!(
        state(&app, records).await,
        ("done".into(), None),
        "the last wins"
    );
    assert!(!apply(&app, &finished(evaluate, "succeeded").unwrap())
        .await
        .unwrap());

    assert_eq!(cursor(&app, RUN_STARTED, VERSION).await.unwrap(), 0);
    confirm(&app, RUN_STARTED, VERSION, 7).await.unwrap();
    confirm(&app, RUN_STARTED, VERSION, 3).await.unwrap();
    assert_eq!(
        cursor(&app, RUN_STARTED, VERSION).await.unwrap(),
        7,
        "never back"
    );
    assert_eq!(cursor(&app, CHAIN_FINISHED, VERSION).await.unwrap(), 0);
}

/// Ruling 121: a failed chain a schedule fired fails the cut that fire
/// opened, once; another fire's cut, or a finished one, stays.
#[tokio::test]
async fn a_failed_fire_fails_its_cut_once() {
    let (_db, app) = app().await;
    let schedule: Uuid = sqlx::query_scalar(
        "INSERT INTO quality.schedules (cron, timezone, fires, dataset, rerun)
         VALUES ('0 2 * * *', 'UTC', 'cut', 'loans', 'block') RETURNING id",
    )
    .fetch_one(&app)
    .await
    .unwrap();
    let extract = job(&app, "extract", Some("loans")).await;
    let epoch: i64 = 1_793_412_000; // 2026-10-31T02:00:00Z
    for (cut, due) in [("2026-10-31", epoch), ("2026-10-30", epoch - 86_400)] {
        sqlx::query(
            "INSERT INTO quality.cuts (dataset, cut, schedule_id, due_at, extract_job)
             VALUES ('loans', $1::date, $2, to_timestamp($3::float8), $4)",
        )
        .bind(cut)
        .bind(schedule)
        .bind(due)
        .bind(extract)
        .execute(&app)
        .await
        .unwrap();
    }
    let steps = json!({ "steps": [
        { "kind": "prepare", "parameters": { "dataset": "loans" } },
        { "kind": "extract", "parameters": { "dataset": "loans", "cut": "2026-10-31", "job": extract } },
        { "kind": "evaluate", "parameters": { "dataset": "loans", "cut": "2026-10-31" } }
    ]});
    sqlx::query(
        "INSERT INTO quality.schedule_fires (schedule, fire_at, steps)
         VALUES ($1, to_timestamp($2::float8), $3)",
    )
    .bind(schedule)
    .bind(epoch)
    .bind(&steps)
    .execute(&app)
    .await
    .unwrap();
    let fire = |at: i64, s: &str| {
        parse(
            CHAIN_FINISHED,
            &json!({ "chain_id": "c", "state": s, "origin": format!("core:{schedule}:{at}") }),
        )
        .unwrap()
    };
    let cut_state = |cut: &'static str| {
        let app = app.clone();
        async move {
            sqlx::query_scalar::<_, String>(
                "SELECT state FROM quality.cuts WHERE dataset = 'loans' AND cut = $1::date",
            )
            .bind(cut)
            .fetch_one(&app)
            .await
            .unwrap()
        }
    };
    assert!(!apply(&app, &fire(epoch, "succeeded")).await.unwrap());
    assert_eq!(cut_state("2026-10-31").await, "extracting");
    assert!(
        !apply(&app, &fire(epoch + 60, "failed")).await.unwrap(),
        "no such fire"
    );
    assert!(apply(&app, &fire(epoch, "failed")).await.unwrap());
    assert_eq!(cut_state("2026-10-31").await, "failed");
    assert_eq!(
        state(&app, extract).await,
        ("failed".into(), Some("engine".into()))
    );
    assert_eq!(
        cut_state("2026-10-30").await,
        "extracting",
        "another fire's cut"
    );
    assert!(!apply(&app, &fire(epoch, "failed")).await.unwrap(), "twice");
    sqlx::query("UPDATE quality.cuts SET state = 'done' WHERE cut = DATE '2026-10-31'")
        .execute(&app)
        .await
        .unwrap();
    assert!(
        !apply(&app, &fire(epoch, "failed")).await.unwrap(),
        "never reopened"
    );
    assert_eq!(cut_state("2026-10-31").await, "done");
}

/// A cut a person opened is a chain keyed by its `extract` job: a chain
/// that fails before any run reported (a bundle refused in `prepare`)
/// fails that job and its cut, once; a done cut is never reopened, and a
/// succeeded chain leaves the cut to its evaluate's report.
#[tokio::test]
async fn an_opened_cuts_failed_chain_fails_its_job_and_cut_once() {
    let (_db, app) = app().await;
    let extract = job(&app, "extract", Some("loans")).await;
    let other = job(&app, "extract", Some("loans")).await;
    for (cut, job) in [("2026-10-31", extract), ("2026-10-30", other)] {
        sqlx::query(
            "INSERT INTO quality.cuts (dataset, cut, due_at, extract_job)
             VALUES ('loans', $1::date, now(), $2)",
        )
        .bind(cut)
        .bind(job)
        .execute(&app)
        .await
        .unwrap();
    }
    sqlx::query("INSERT INTO quality.chain_starts (job, chain_id) VALUES ($1, 'chain-9')")
        .bind(extract)
        .execute(&app)
        .await
        .unwrap();
    let finished = |id: Uuid, s: &str| {
        parse(
            CHAIN_FINISHED,
            &json!({ "chain_id": "chain-9", "state": s, "origin": format!("core-job:{id}") }),
        )
        .unwrap()
    };
    let cut_state = |cut: &'static str| {
        let app = app.clone();
        async move {
            sqlx::query_scalar::<_, String>(
                "SELECT state FROM quality.cuts WHERE dataset = 'loans' AND cut = $1::date",
            )
            .bind(cut)
            .fetch_one(&app)
            .await
            .unwrap()
        }
    };
    assert_eq!(state(&app, extract).await.0, "queued");
    assert!(apply(&app, &finished(extract, "failed")).await.unwrap());
    assert_eq!(
        state(&app, extract).await,
        ("failed".into(), Some("engine".into()))
    );
    assert_eq!(cut_state("2026-10-31").await, "failed");
    assert_eq!(cut_state("2026-10-30").await, "extracting", "another cut");
    assert_eq!(state(&app, other).await.0, "queued");
    assert!(
        !apply(&app, &finished(extract, "failed")).await.unwrap(),
        "twice"
    );

    // A cut opened again (rerun) with a job failed before its chain ended.
    sqlx::query("UPDATE quality.cuts SET state = 'evaluating' WHERE cut = DATE '2026-10-31'")
        .execute(&app)
        .await
        .unwrap();
    assert!(apply(&app, &finished(extract, "failed")).await.unwrap());
    assert_eq!(cut_state("2026-10-31").await, "failed", "never left open");

    // A repetition that succeeds: the job done, the cut its report's.
    assert!(apply(&app, &finished(extract, "succeeded")).await.unwrap());
    assert_eq!(state(&app, extract).await, ("done".into(), None));
    assert_eq!(cut_state("2026-10-31").await, "failed");
    sqlx::query("UPDATE quality.cuts SET state = 'done' WHERE cut = DATE '2026-10-31'")
        .execute(&app)
        .await
        .unwrap();
    apply(&app, &finished(extract, "failed")).await.unwrap();
    assert_eq!(cut_state("2026-10-31").await, "done", "never reopened");
}

/// A run of an opened cut's chain starts its `extract` job.
#[tokio::test]
async fn an_opened_cuts_chain_runs_its_extract_job() {
    let (_db, app) = app().await;
    let extract = job(&app, "extract", Some("loans")).await;
    sqlx::query("INSERT INTO quality.chain_starts (job, chain_id) VALUES ($1, 'chain-7')")
        .bind(extract)
        .execute(&app)
        .await
        .unwrap();
    let started = parse(
        RUN_STARTED,
        &json!({ "run_id": "r", "chain_id": "chain-7" }),
    )
    .unwrap();
    assert!(apply(&app, &started).await.unwrap());
    assert_eq!(state(&app, extract).await.0, "running");
}

/// At start, a cut left open by a chain that ended before its end could
/// be applied (the event already past the cursor) is settled failed with
/// its job; a cut whose chain has not ended is left, and twice is once.
#[tokio::test]
async fn at_start_an_opened_cut_whose_chain_ended_is_settled_failed() {
    let (db, app) = app().await;
    sqlx::query("GRANT SELECT ON quality.received_events TO app")
        .execute(&db.pool)
        .await
        .unwrap();
    let ended = job(&app, "extract", Some("loans")).await;
    let running = job(&app, "extract", Some("loans")).await;
    for (cut, job) in [("2026-10-31", ended), ("2026-10-30", running)] {
        sqlx::query(
            "INSERT INTO quality.cuts (dataset, cut, due_at, extract_job)
             VALUES ('loans', $1::date, now(), $2)",
        )
        .bind(cut)
        .bind(job)
        .execute(&app)
        .await
        .unwrap();
    }
    sqlx::query(
        "INSERT INTO quality.received_events (seq, id, topic, version, publisher, occurred_at, data)
         VALUES (1, gen_random_uuid(), $1, 1, 'orchestrator', now(), $2)",
    )
    .bind(CHAIN_FINISHED)
    .bind(json!({ "chain_id": "c", "state": "failed", "origin": format!("core-job:{ended}") }))
    .execute(&db.pool)
    .await
    .unwrap();
    assert_eq!(settle_ended(&app).await.unwrap(), 1);
    let cut = |d: &'static str| {
        let app = app.clone();
        async move {
            sqlx::query_scalar::<_, String>("SELECT state FROM quality.cuts WHERE cut = $1::date")
                .bind(d)
                .fetch_one(&app)
                .await
                .unwrap()
        }
    };
    assert_eq!(cut("2026-10-31").await, "failed");
    assert_eq!(
        state(&app, ended).await,
        ("failed".into(), Some("engine".into()))
    );
    assert_eq!(
        cut("2026-10-30").await,
        "extracting",
        "its chain has not ended"
    );
    assert_eq!(state(&app, running).await.0, "queued");
    assert_eq!(settle_ended(&app).await.unwrap(), 0, "once");
}

/// A failed chain's job says why when quality knows it (2026-12-24: a map
/// failed as `engine` and the person read nothing): the bundle it refused
/// for the job's run, or the newer failed report with the engine's words.
#[tokio::test]
async fn a_failed_chain_keeps_the_refusal_or_the_reports_cause() {
    let (_db, app) = app().await;
    let finished = |id: Uuid| {
        parse(
            CHAIN_FINISHED,
            &json!({ "chain_id": "c", "state": "failed", "origin": format!("core-job:{id}") }),
        )
        .unwrap()
    };
    let map = job(&app, "map", Some("ventas")).await;
    sqlx::query(
        "INSERT INTO quality.bundle_refusals (run, kind, dataset, class)
         VALUES ($1, 'map', 'ventas', 'table_not_listed')",
    )
    .bind(map.to_string())
    .execute(&app)
    .await
    .unwrap();
    apply(&app, &finished(map)).await.unwrap();
    assert_eq!(
        state(&app, map).await,
        ("failed".into(), Some("table_not_listed".into()))
    );
    let cause = quality::job_failure::cause(&app, map)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(cause.class, "table_not_listed");
    assert_eq!(cause.message, None);

    // A run that compiled and failed on Trino: its class and its words.
    let records = job(&app, "records", None).await;
    sqlx::query(
        "INSERT INTO quality.job_reports (run, state, error_class, report, reported_by)
         VALUES ($1, 'failed', 'statement_failed', $2, 'engine-trino')",
    )
    .bind(records.to_string())
    .bind(json!({ "statements": [
        { "id": "a", "state": "done" },
        { "id": "b", "state": "failed", "message": "Table 'x' does not exist\n" },
    ] }))
    .execute(&app)
    .await
    .unwrap();
    apply(&app, &finished(records)).await.unwrap();
    assert_eq!(
        state(&app, records).await.1.as_deref(),
        Some("statement_failed")
    );
    let cause = quality::job_failure::cause(&app, records)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(cause.message.as_deref(), Some("Table 'x' does not exist"));

    // Nothing known: `engine`, as before.
    let other = job(&app, "records", None).await;
    apply(&app, &finished(other)).await.unwrap();
    assert_eq!(state(&app, other).await.1.as_deref(), Some("engine"));
}

/// A chain that failed with no report and no refusal (its run interrupted
/// as `trino_unavailable`, repeated until the orchestrator gave up) says
/// the class of its newest failed run, from `orchestrator.run.finished`
/// (2026-12-28: a map said only "the engine did not say why"); quality's
/// own cause, with the engine's words, still comes first.
#[tokio::test]
async fn a_chain_with_no_report_says_its_runs_class() {
    let (db, app) = app().await;
    sqlx::query("GRANT SELECT ON quality.received_events TO app")
        .execute(&db.pool)
        .await
        .unwrap();
    let map = job(&app, "map", Some("redeban_ea")).await;
    sqlx::query("INSERT INTO quality.chain_starts (job, chain_id) VALUES ($1, 'chain-r')")
        .bind(map)
        .execute(&app)
        .await
        .unwrap();
    let run_end = |seq: i64, class: &str, at: &str| {
        let db = db.pool.clone();
        let data = json!({ "run_id": format!("r{seq}"), "chain_id": "chain-r",
            "state": "failed", "error_class": class });
        let at = at.to_string();
        async move {
            sqlx::query(
                "INSERT INTO quality.received_events
                        (seq, id, topic, version, publisher, occurred_at, data)
                 VALUES ($1, gen_random_uuid(), $2, 1, 'orchestrator', $3::timestamptz, $4)",
            )
            .bind(seq)
            .bind(quality::job_events::RUN_FINISHED)
            .bind(at)
            .bind(data)
            .execute(&db)
            .await
            .unwrap();
        }
    };
    run_end(1, "trino_starting", "2026-12-29T01:07:00Z").await;
    run_end(2, "trino_unavailable", "2026-12-29T01:37:00Z").await;
    let cause = quality::job_failure::cause(&app, map)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (cause.class.as_str(), cause.message.as_deref()),
        ("trino_unavailable", None)
    );
    // The job stored `engine` (the run's end came after the chain's): the
    // map's error, as read, is the class.
    assert_eq!(
        quality::job_failure::shown_error(Some("engine".into()), Some(&cause)).as_deref(),
        Some("trino_unavailable")
    );

    // A report of the job's own run wins over the orchestrator's class.
    sqlx::query(
        "INSERT INTO quality.job_reports (run, state, error_class, report, reported_by,
                                          received_at)
         VALUES ($1, 'failed', 'statement_failed', $2, 'engine-trino', '2026-12-29T01:00:00Z')",
    )
    .bind(map.to_string())
    .bind(json!({ "statements": [{ "id": "p", "state": "failed", "message": "boom" }] }))
    .execute(&app)
    .await
    .unwrap();
    let cause = quality::job_failure::cause(&app, map)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(cause.class, "statement_failed");
}

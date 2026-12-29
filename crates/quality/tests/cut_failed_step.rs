//! The step a failed cut failed at (decision 0090) on an ephemeral
//! PostgreSQL: the last step asked for the cut, a bundle pinned or refused,
//! with the class the core refused it with or its run reported; none when
//! that step ended done. Synthetic ids only.

use contracts::ModuleRegistry;
use quality::job_events::{apply, parse, CHAIN_FINISHED};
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
        "ALTER TABLE quality.cuts OWNER TO app",
        "ALTER TABLE quality.job_bundles OWNER TO app",
        "ALTER TABLE quality.job_reports OWNER TO app",
        "ALTER TABLE quality.bundle_refusals OWNER TO app",
        "GRANT SELECT ON quality.chain_starts, quality.received_events TO app",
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

/// A run of `kind` asked `minutes` ago, pinned, with its report if any.
async fn asked(
    app: &sqlx::PgPool,
    kind: &str,
    cut: Option<&str>,
    minutes: i32,
    report: Option<(&str, Option<&str>)>,
) {
    let run = Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO quality.job_bundles (run, kind, dataset, cut, digest, bundle, asked_by, created_at)
         VALUES ($1, $2, 'loans', $3::date, 'd', 'b', 'w', now() - make_interval(mins => $4))",
    )
    .bind(&run)
    .bind(kind)
    .bind(cut)
    .bind(minutes)
    .execute(app)
    .await
    .unwrap();
    if let Some((state, class)) = report {
        sqlx::query(
            "INSERT INTO quality.job_reports (run, state, error_class, report, reported_by)
             VALUES ($1, $2, $3, '{}', 'w')",
        )
        .bind(&run)
        .bind(state)
        .bind(class)
        .execute(app)
        .await
        .unwrap();
    }
}

async fn failed_at(app: &sqlx::PgPool) -> (String, Option<String>, Option<String>) {
    sqlx::query_as(
        "SELECT state, failed_step, failed_class FROM quality.cuts
          WHERE dataset = 'loans' AND cut = DATE '2026-10-31'",
    )
    .fetch_one(app)
    .await
    .unwrap()
}

#[tokio::test]
async fn a_failed_cut_names_the_step_it_failed_at_and_why() {
    let (_db, app) = app().await;
    let extract: Uuid = sqlx::query_scalar(
        "INSERT INTO quality.jobs (kind, dataset, parameters) VALUES ('extract', 'loans', '{}')
         RETURNING id",
    )
    .fetch_one(&app)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO quality.cuts (dataset, cut, due_at, extract_job)
         VALUES ('loans', DATE '2026-10-31', now(), $1)",
    )
    .bind(extract)
    .execute(&app)
    .await
    .unwrap();
    let cut = Some("2026-10-31");
    asked(&app, "prepare", None, 9, Some(("done", None))).await;
    asked(&app, "extract", cut, 8, Some(("done", None))).await;
    asked(&app, "derive", cut, 7, Some(("done", None))).await;
    // Another cut's and a rule test's asks are not this chain's steps.
    asked(&app, "evaluate", Some("2026-10-30"), 1, None).await;
    asked(&app, "test_rule", cut, 1, None).await;
    sqlx::query(
        "INSERT INTO quality.bundle_refusals (run, kind, dataset, cut, class, refused_at)
         VALUES ('r-evaluate', 'evaluate', 'loans', DATE '2026-10-31', 'rules_invalid',
                 now() - interval '5 minutes')",
    )
    .execute(&app)
    .await
    .unwrap();

    let finished = parse(
        CHAIN_FINISHED,
        &json!({ "chain_id": "c", "state": "failed", "origin": format!("core-job:{extract}") }),
    )
    .unwrap();
    assert!(apply(&app, &finished).await.unwrap());
    assert_eq!(
        failed_at(&app).await,
        (
            "failed".into(),
            Some("evaluate".into()),
            Some("rules_invalid".into())
        )
    );

    // Opened again, its derive's run reports failed: the step and class
    // are that run's, not the earlier refusal's.
    let reopen = "UPDATE quality.cuts SET state = 'extracting' WHERE cut = DATE '2026-10-31'";
    sqlx::query(reopen).execute(&app).await.unwrap();
    asked(
        &app,
        "derive",
        cut,
        0,
        Some(("failed", Some("statement_failed"))),
    )
    .await;
    assert!(apply(&app, &finished).await.unwrap());
    assert_eq!(
        failed_at(&app).await,
        (
            "failed".into(),
            Some("derive".into()),
            Some("statement_failed".into())
        )
    );

    // A last step that ended done did not fail: no step is named.
    sqlx::query(reopen).execute(&app).await.unwrap();
    sqlx::query("UPDATE quality.job_bundles SET created_at = now() - interval '1 hour' WHERE kind = 'derive'")
        .execute(&app)
        .await
        .unwrap();
    asked(&app, "prepare", None, 0, Some(("done", None))).await;
    assert!(apply(&app, &finished).await.unwrap());
    assert_eq!(failed_at(&app).await, ("failed".into(), None, None));

    // A `domains` step refused for a referenced dataset's missing cut
    // (2026-12-25: shown as "failed at extract: engine"): the cut failed
    // at evaluate, with that class.
    sqlx::query(reopen).execute(&app).await.unwrap();
    asked(&app, "derive", cut, 0, Some(("done", None))).await;
    sqlx::query(
        "INSERT INTO quality.bundle_refusals (run, kind, dataset, cut, class, refused_at)
         VALUES ('r-domains', 'domains', 'loans', DATE '2026-10-31', 'reference_cut_missing',
                 now() + interval '1 second')",
    )
    .execute(&app)
    .await
    .unwrap();
    assert!(apply(&app, &finished).await.unwrap());
    assert_eq!(
        failed_at(&app).await,
        (
            "failed".into(),
            Some("evaluate".into()),
            Some("reference_cut_missing".into())
        )
    );
}

//! The health figures read from PostgreSQL (decision 0092, point 6), over an
//! ephemeral database as the application's role: the queue by kind and
//! state, and the lake's last maintenance by scope from the runs' reports.
//! Synthetic names only.

use contracts::ModuleRegistry;
use quality::health_metrics::{maintenance, queue, QueueRow};
use quality::module::QualityModule;
use quality_store::module_migrations::PgModuleMigrator;
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use uuid::Uuid;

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
    for t in ["jobs", "job_bundles", "job_reports"] {
        sqlx::query(&format!("ALTER TABLE quality.{t} OWNER TO app"))
            .execute(&db.pool)
            .await
            .unwrap();
    }
    sqlx::query("GRANT USAGE ON SCHEMA quality TO app")
        .execute(&db.pool)
        .await
        .unwrap();
    let app = PgPoolOptions::new()
        .max_connections(2)
        .connect_with(options)
        .await
        .unwrap();
    (db, app)
}

#[tokio::test]
async fn the_queue_is_counted_by_kind_and_state() {
    let (_db, app) = app().await;
    for (kind, state, not_before, lease) in [
        ("evaluate", "queued", "now() - interval '1 minute'", "NULL"),
        ("evaluate", "queued", "now() + interval '5 minutes'", "NULL"),
        (
            "evaluate",
            "running",
            "now()",
            "now() + interval '1 minute'",
        ),
        (
            "evaluate",
            "running",
            "now()",
            "now() - interval '1 minute'",
        ),
        ("map", "done", "now()", "NULL"),
    ] {
        sqlx::query(&format!(
            "INSERT INTO quality.jobs (kind, dataset, state, not_before, lease_until)
             VALUES ($1, 'dataset-x', $2, {not_before}, {lease})"
        ))
        .bind(kind)
        .bind(state)
        .execute(&app)
        .await
        .unwrap();
    }
    let rows = queue(&app).await.unwrap();
    assert_eq!(
        rows,
        [QueueRow {
            kind: "evaluate".into(),
            ready: 1,
            waiting: 1,
            running: 1,
            lease_expired: 1,
        }]
    );
}

/// A `maintain` run of `dataset` (gold for `None`), reported `state`
/// `ago` hours ago.
async fn maintained(app: &PgPool, dataset: Option<&str>, state: &str, ago: i32) {
    let run = Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO quality.job_bundles (run, kind, dataset, digest, bundle, asked_by)
         VALUES ($1, 'maintain', $2, 'd', 'b', 'w')",
    )
    .bind(&run)
    .bind(dataset)
    .execute(app)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO quality.job_reports (run, state, report, reported_by, received_at)
         VALUES ($1, $2, '{}', 'w', now() - make_interval(hours => $3))",
    )
    .bind(&run)
    .bind(state)
    .bind(ago)
    .execute(app)
    .await
    .unwrap();
}

#[tokio::test]
async fn the_maintenance_is_read_by_scope() {
    let (_db, app) = app().await;
    let (gold, datasets) = maintenance(&app).await.unwrap();
    assert_eq!((gold.last_done, datasets.last_done), (0.0, 0.0));

    maintained(&app, None, "done", 30).await;
    maintained(&app, None, "done", 6).await;
    maintained(&app, Some("loans"), "done", 50).await;
    maintained(&app, Some("loans"), "done", 2).await;
    maintained(&app, Some("members"), "done", 20).await;
    maintained(&app, Some("members"), "failed", 1).await;
    let now: f64 = sqlx::query_scalar("SELECT extract(epoch FROM now())::float8")
        .fetch_one(&app)
        .await
        .unwrap();
    let hours = |at: f64| ((now - at) / 3600.0).round();
    let (gold, datasets) = maintenance(&app).await.unwrap();
    // Gold: its newest done; datasets: the oldest of each one's newest done.
    assert_eq!(hours(gold.last_done), 6.0);
    assert_eq!(gold.last_failed, 0.0);
    assert_eq!(hours(datasets.last_done), 20.0);
    assert_eq!(hours(datasets.last_failed), 1.0);
}

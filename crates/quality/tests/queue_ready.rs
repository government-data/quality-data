//! The queue's ready jobs by kind, on an ephemeral PostgreSQL as the
//! application's role (decision 0071, point 8): only jobs queued and past
//! their backoff count, and the oldest's wait is from when it became ready.

use contracts::ModuleRegistry;
use quality::module::QualityModule;
use quality::queue_ready::{ready, Ready};
use quality_store::module_migrations::PgModuleMigrator;
use sqlx::postgres::PgPoolOptions;

#[tokio::test]
async fn ready_jobs_are_counted_by_kind() {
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
    ] {
        sqlx::query(sql).execute(&db.pool).await.unwrap();
    }
    // Synthetic jobs: two evaluations ready (one waiting ten minutes), one
    // in backoff, one running and one done.
    for (kind, state, not_before) in [
        ("evaluate", "queued", "now() - interval '10 minutes'"),
        ("evaluate", "queued", "now()"),
        ("evaluate", "queued", "now() + interval '5 minutes'"),
        ("extract", "running", "now()"),
        ("map", "done", "now()"),
    ] {
        sqlx::query(&format!(
            "INSERT INTO quality.jobs (kind, dataset, state, not_before)
             VALUES ($1, 'dataset-x', $2, {not_before})"
        ))
        .bind(kind)
        .bind(state)
        .execute(&db.pool)
        .await
        .unwrap();
    }
    let app = PgPoolOptions::new()
        .max_connections(2)
        .connect_with(options)
        .await
        .unwrap();

    let a: Vec<Ready> = ready(&app).await.unwrap();
    assert_eq!(a.len(), 1, "{a:?}");
    assert_eq!((a[0].kind.as_str(), a[0].jobs), ("evaluate", 2));
    assert!((590.0..700.0).contains(&a[0].oldest_seconds), "{a:?}");
}

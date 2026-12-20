//! A deleted campaign's removal from gold tried again (decision 0098): a
//! failed `campaign_progress` job `{"forget": id}` is queued again after a
//! growing wait, once per dataset and campaign, until one is done or the
//! tries run out; a campaign that exists again is left alone. Synthetic
//! rows only.

use contracts::ModuleRegistry;
use quality::campaigns::progress::{retry_forgets, FORGET_TRIES, JOB_KIND};
use quality::module::QualityModule;
use quality_store::module_migrations::PgModuleMigrator;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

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

/// A forget job of `dataset` for `campaign` in `state`, finished `ago`.
async fn forget(pool: &PgPool, dataset: &str, campaign: &str, state: &str, ago: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO quality.jobs (kind, dataset, parameters, state, finished_at)
         VALUES ($1, $2, $3, $4, now() - $5::interval) RETURNING id",
    )
    .bind(JOB_KIND)
    .bind(dataset)
    .bind(json!({ "forget": campaign }))
    .bind(state)
    .bind(ago)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn queued(pool: &PgPool, campaign: &str) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT dataset FROM quality.jobs
          WHERE kind = $1 AND state = 'queued' AND parameters->>'forget' = $2
          ORDER BY dataset",
    )
    .bind(JOB_KIND)
    .bind(campaign)
    .fetch_all(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn a_failed_removal_is_queued_again_after_a_growing_wait() {
    let db = db().await;
    let pool = &db.pool;
    let gone = Uuid::new_v4().to_string();
    forget(pool, "clients", &gone, "failed", "2 minutes").await;
    forget(pool, "loans", &gone, "done", "2 minutes").await;

    let jobs = retry_forgets(pool).await.unwrap();
    assert_eq!(jobs.len(), 1, "only the failed dataset");
    assert_eq!(queued(pool, &gone).await, ["clients"]);
    assert!(retry_forgets(pool).await.unwrap().is_empty(), "one queued");

    // It failed again just now: the second retry waits two minutes.
    sqlx::query("UPDATE quality.jobs SET state = 'failed', finished_at = now() WHERE id = $1")
        .bind(jobs[0])
        .execute(pool)
        .await
        .unwrap();
    assert!(retry_forgets(pool).await.unwrap().is_empty(), "waiting");
    sqlx::query(
        "UPDATE quality.jobs SET finished_at = now() - interval '121 seconds' WHERE id = $1",
    )
    .bind(jobs[0])
    .execute(pool)
    .await
    .unwrap();
    let again = retry_forgets(pool).await.unwrap();
    assert_eq!(again.len(), 1);
    sqlx::query("UPDATE quality.jobs SET state = 'done', finished_at = now() WHERE id = $1")
        .bind(again[0])
        .execute(pool)
        .await
        .unwrap();
    assert!(retry_forgets(pool).await.unwrap().is_empty(), "removed");
}

#[tokio::test]
async fn the_tries_run_out_and_a_live_campaign_is_left_alone() {
    let db = db().await;
    let pool = &db.pool;
    let stubborn = Uuid::new_v4().to_string();
    for _ in 0..FORGET_TRIES {
        forget(pool, "clients", &stubborn, "failed", "2 days").await;
    }
    assert!(
        retry_forgets(pool).await.unwrap().is_empty(),
        "tries run out"
    );

    let live = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO quality.campaigns (id, name, datasets, rules, owners, advisors, starts_on,
                ends_on, goal, schedule, created_by, updated_by)
         VALUES ($1, 'Viva', ARRAY['clients'], '[]', '\"all\"', '\"all\"', current_date, current_date,
                 '{}', '{}', 'a', 'a')",
    )
    .bind(live)
    .execute(pool)
    .await
    .unwrap();
    forget(pool, "clients", &live.to_string(), "failed", "1 hour").await;
    assert!(retry_forgets(pool).await.unwrap().is_empty(), "exists");
}

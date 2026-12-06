//! A `maintain`'s facts from PostgreSQL (decision 0090, rulings 123 to
//! 125), over an ephemeral database: the cuts accepted since the last
//! finished run of the same scope, each cut's superseded loads, and the
//! old runs whose scratch rows may be left. Synthetic names only.

use contracts::ModuleRegistry;
use quality::maintain_run::facts;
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
    for t in ["jobs", "cuts", "job_bundles", "job_reports"] {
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

/// A run of `kind` over `dataset`'s `cut`, made `ago` hours ago and
/// reported `done` then if `done`.
async fn run(
    app: &PgPool,
    kind: &str,
    dataset: Option<&str>,
    cut: Option<&str>,
    ago: i32,
    done: bool,
) -> String {
    let run = Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO quality.job_bundles (run, kind, dataset, cut, digest, bundle, asked_by, created_at)
         VALUES ($1, $2, $3, $4::date, 'd', 'b', 'w', now() - make_interval(hours => $5))",
    )
    .bind(&run)
    .bind(kind)
    .bind(dataset)
    .bind(cut)
    .bind(ago)
    .execute(app)
    .await
    .unwrap();
    if done {
        sqlx::query(
            "INSERT INTO quality.job_reports (run, state, report, reported_by, received_at)
             VALUES ($1, 'done', '{}', 'w', now() - make_interval(hours => $2))",
        )
        .bind(&run)
        .bind(ago)
        .execute(app)
        .await
        .unwrap();
    }
    run
}

/// `dataset`'s cut, done, accepted from load `accepted`.
async fn cut(app: &PgPool, dataset: &str, cut: &str, accepted: Uuid) {
    sqlx::query(
        "INSERT INTO quality.cuts (dataset, cut, state, extract_job, due_at)
         VALUES ($1, $2::date, 'done', $3, now())",
    )
    .bind(dataset)
    .bind(cut)
    .bind(accepted)
    .execute(app)
    .await
    .unwrap();
}

#[tokio::test]
async fn a_maintain_takes_the_cuts_accepted_since_its_last_run_and_what_they_superseded() {
    let (_db, app) = app().await;
    let accepted = Uuid::new_v4();
    cut(&app, "loans", "2026-10-30", Uuid::new_v4()).await;
    cut(&app, "loans", "2026-10-31", accepted).await;
    cut(&app, "cards", "2026-10-31", Uuid::new_v4()).await;
    // Before any maintain, every done cut of its scope.
    let first = facts(&app, Some("loans")).await.unwrap();
    assert_eq!(
        first.cuts,
        [
            ("loans".to_string(), "2026-10-30".to_string()),
            ("loans".into(), "2026-10-31".into())
        ]
    );
    // A maintain of loans finished 10 hours ago; since then only the 31st
    // was evaluated again, after a second extraction.
    run(&app, "maintain", Some("loans"), None, 10, true).await;
    run(
        &app,
        "evaluate",
        Some("loans"),
        Some("2026-10-30"),
        20,
        true,
    )
    .await;
    run(&app, "evaluate", Some("loans"), Some("2026-10-31"), 2, true).await;
    // Its accepted load is its last extraction run reported done (ruling
    // 67); the earlier one is superseded, and so is one that failed.
    let superseded = run(&app, "extract", Some("loans"), Some("2026-10-31"), 4, true).await;
    run(&app, "extract", Some("loans"), Some("2026-10-31"), 3, true).await;
    let old = run(
        &app,
        "evaluate",
        Some("loans"),
        Some("2026-10-29"),
        30,
        false,
    )
    .await;
    run(
        &app,
        "evaluate",
        Some("loans"),
        Some("2026-10-28"),
        60,
        false,
    )
    .await;
    let f = facts(&app, Some("loans")).await.unwrap();
    assert_eq!(f.cuts, [("loans".to_string(), "2026-10-31".to_string())]);
    assert_eq!(
        f.superseded,
        [("2026-10-31".to_string(), superseded.clone())]
    );
    let failed = run(&app, "extract", Some("loans"), Some("2026-10-31"), 1, false).await;
    let mut want = vec![("2026-10-31".to_string(), superseded)];
    want.push(("2026-10-31".to_string(), failed));
    want.sort();
    assert_eq!(facts(&app, Some("loans")).await.unwrap().superseded, want);
    assert_eq!(
        f.scratch_runs,
        [old],
        "older than a day, since a day before the last"
    );
    // Gold's scope is its own: no maintain of gold yet, every dataset.
    let gold = facts(&app, None).await.unwrap();
    assert_eq!(gold.cuts.len(), 3);
    assert!(gold.superseded.is_empty() && gold.scratch_runs.is_empty());
}

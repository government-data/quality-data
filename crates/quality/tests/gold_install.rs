//! Gold's install (decision 0090, ruling of 2026-12-01 on gap B): queued
//! once per engine and compiler version until one ends done; the findings
//! key generated once, kept sealed, the same at every ask.

use contracts::ModuleRegistry;
use quality::gold_install::{findings_key, layers_of, queue_if_due};
use quality::layers_install::{of_parameters, parameters, LayersBucket};
use quality::module::QualityModule;
use quality::source_store::Sealer;
use quality_store::module_migrations::PgModuleMigrator;
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;

/// Seals by reversing, so a sealed key is never the key.
struct Reversed;
impl Sealer for Reversed {
    fn seal(&self, plain: &str) -> Result<String, String> {
        Ok(format!(
            "sealed:{}",
            plain.chars().rev().collect::<String>()
        ))
    }
    fn open(&self, sealed: &str) -> Result<String, String> {
        let s = sealed.strip_prefix("sealed:").ok_or("not sealed")?;
        Ok(s.chars().rev().collect())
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
        "ALTER TABLE quality.findings_keys OWNER TO app",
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

#[tokio::test]
async fn an_install_is_queued_once_per_version_until_one_is_done() {
    let (_db, app) = app().await;
    let v1 = "engine-trino@0.1.4/quality-jobs 0.1.0";
    let job = queue_if_due(&app, v1, &serde_json::json!({}))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        queue_if_due(&app, v1, &serde_json::json!({}))
            .await
            .unwrap(),
        None,
        "queued"
    );
    sqlx::query(
        "UPDATE quality.jobs SET state = 'failed', finished_at = now() - interval '61 seconds'
          WHERE id = $1",
    )
    .bind(job)
    .execute(&app)
    .await
    .unwrap();
    let again = queue_if_due(&app, v1, &serde_json::json!({}))
        .await
        .unwrap()
        .unwrap();
    sqlx::query("UPDATE quality.jobs SET state = 'done' WHERE id = $1")
        .bind(again)
        .execute(&app)
        .await
        .unwrap();
    assert_eq!(
        queue_if_due(&app, v1, &serde_json::json!({}))
            .await
            .unwrap(),
        None,
        "installed"
    );
    let v2 = "engine-trino@0.1.5/quality-jobs 0.1.0";
    assert!(
        queue_if_due(&app, v2, &serde_json::json!({}))
            .await
            .unwrap()
            .is_some(),
        "updated"
    );
    let (kind, dataset): (String, Option<String>) =
        sqlx::query_as("SELECT kind, dataset FROM quality.jobs WHERE id = $1")
            .bind(job)
            .fetch_one(&app)
            .await
            .unwrap();
    assert_eq!((kind.as_str(), dataset), ("install", None));
}

#[tokio::test]
async fn going_back_to_an_earlier_version_installs_again() {
    let (_db, app) = app().await;
    let done = |job: uuid::Uuid, at: &'static str| {
        let app = app.clone();
        async move {
            sqlx::query(&format!(
                "UPDATE quality.jobs SET state = 'done', finished_at = now() - interval '{at}' WHERE id = $1"
            ))
            .bind(job)
            .execute(&app)
            .await
            .unwrap();
        }
    };
    let (a, ab) = ("layers:datos-a=1", "layers:datos-a=1,pw=1");
    let first = queue_if_due(&app, a, &serde_json::json!({}))
        .await
        .unwrap()
        .unwrap();
    done(first, "10 minutes").await;
    let second = queue_if_due(&app, ab, &serde_json::json!({}))
        .await
        .unwrap()
        .unwrap();
    done(second, "5 minutes").await;
    assert_eq!(
        queue_if_due(&app, ab, &serde_json::json!({}))
            .await
            .unwrap(),
        None,
        "current"
    );
    let back = queue_if_due(&app, a, &serde_json::json!({})).await.unwrap();
    assert!(back.is_some(), "the bucket left out again: installed again");
    assert_eq!(
        queue_if_due(&app, a, &serde_json::json!({})).await.unwrap(),
        None,
        "queued"
    );
}

#[tokio::test]
async fn the_findings_key_is_made_once_and_kept_sealed() {
    let (_db, app) = app().await;
    let key = findings_key(&app, &Reversed).await.unwrap();
    assert_eq!(key.len(), 64);
    assert_eq!(findings_key(&app, &Reversed).await.unwrap(), key);
    let sealed: String = sqlx::query_scalar("SELECT sealed FROM quality.findings_keys")
        .fetch_one(&app)
        .await
        .unwrap();
    assert!(!sealed.contains(&key));
}

/// A failing install backs off 1, 2, 4… minutes after its last failure, at
/// most 30; a new version starts again at once.
#[tokio::test]
async fn a_failing_install_backs_off_up_to_half_an_hour() {
    let (_db, app) = app().await;
    let v1 = "engine-trino@0.1.4/quality-jobs 0.1.0";
    // Every failure so far ended `secs` ago; whether no install is queued.
    let waits = |secs: f64| {
        let app = app.clone();
        async move {
            sqlx::query(
                "UPDATE quality.jobs SET finished_at = now() - make_interval(secs => $1)
                  WHERE state = 'failed'",
            )
            .bind(secs)
            .execute(&app)
            .await
            .unwrap();
            queue_if_due(&app, v1, &serde_json::json!({}))
                .await
                .unwrap()
        }
    };
    // One more failure, once the earlier ones are long past.
    let fail = |app: sqlx::PgPool| async move {
        let job = waits(7200.0).await.expect("due");
        sqlx::query("UPDATE quality.jobs SET state = 'failed', finished_at = now() WHERE id = $1")
            .bind(job)
            .execute(&app)
            .await
            .unwrap();
    };
    fail(app.clone()).await;
    assert!(waits(50.0).await.is_none(), "1 minute after the first");
    fail(app.clone()).await;
    assert!(waits(110.0).await.is_none(), "2 after the second");
    fail(app.clone()).await;
    assert!(waits(230.0).await.is_none(), "4 after the third");
    for _ in 0..4 {
        fail(app.clone()).await;
    }
    assert!(waits(29.0 * 60.0).await.is_none(), "never more than 30");
    assert!(waits(31.0 * 60.0).await.is_some(), "due after 30");
    let v2 = "engine-trino@0.1.5/quality-jobs 0.1.0";
    assert!(
        queue_if_due(&app, v2, &serde_json::json!({}))
            .await
            .unwrap()
            .is_some(),
        "a new version at once"
    );
}

#[tokio::test]
async fn an_install_carries_its_layers_and_reads_the_last_done_s() {
    let (_db, app) = app().await;
    let a = |r| LayersBucket {
        bucket: "datos-a".into(),
        revision: r,
    };
    let first = queue_if_due(&app, "v1", &parameters(&[a(1)], "x"))
        .await
        .unwrap()
        .unwrap();
    sqlx::query("UPDATE quality.jobs SET state = 'done', finished_at = now() WHERE id = $1")
        .bind(first)
        .execute(&app)
        .await
        .unwrap();
    let second = queue_if_due(&app, "v2", &parameters(&[a(2)], "x"))
        .await
        .unwrap()
        .unwrap();
    let (this, last) = layers_of(&app, &second.to_string()).await.unwrap();
    assert_eq!(this["version"], "v2");
    assert_eq!(of_parameters(&this).0, [a(2)]);
    assert_eq!(of_parameters(&last.unwrap()).0, [a(1)]);
}

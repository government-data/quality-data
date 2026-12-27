//! A configuration release's layouts (decision 0114, amendment of
//! 2026-12-27, ruling 8) on an ephemeral PostgreSQL: kept on receipt,
//! saved to the source only once their release is applied and the source
//! exists, recorded in `layout_changes` by `configuration:<version>`, left
//! alone when applied again with the same fingerprint; a source deleted
//! takes them again when made anew. Synthetic values only.

use quality::files_layouts_declared::{apply, keep};
use quality::files_layouts_release::{declare, LayoutIn};
use quality::module::QualityModule;
use quality_store::module_migrations::PgModuleMigrator;
use sqlx::PgPool;

const YAML: &str = r#"
parts:
  detalle:
    folder: entregas
    pattern: "plano_{yyyymmdd}.txt"
    layout:
      format: {format: fixed_width, line_end: crlf}
      encoding: ISO-8859-1
      header: false
      columns:
        - {name: cuenta, type: {kind: text}, start: 1, end: 4}
        - {name: valor, type: {kind: integer}, start: 5, end: 9}
"#;

async fn migrated() -> testkit::TestDb {
    let db = testkit::spawn_test_db().await;
    sqlx::query("CREATE ROLE qd_queue LOGIN PASSWORD 'queue'")
        .execute(&db.pool)
        .await
        .unwrap();
    let mut migrator = PgModuleMigrator::load(&db.pool).await.unwrap();
    contracts::ModuleRegistry::new()
        .register(QualityModule::default())
        .run_migrations(&mut migrator)
        .unwrap();
    migrator.run(&db.pool).await.unwrap();
    db
}

async fn release(pool: &PgPool, version: &str, state: &str) {
    sqlx::query(
        "INSERT INTO quality.configuration_releases
            (version, sha256, repository, source_tag, source_commit, operator, state)
         VALUES ($1, repeat('a', 64), 'x/y', 'v' || $1, 'c', 'op', $2)
         ON CONFLICT DO NOTHING",
    )
    .bind(version)
    .bind(state)
    .execute(pool)
    .await
    .unwrap();
}

async fn count(pool: &PgPool, sql: &str) -> i64 {
    sqlx::query_scalar(sql).fetch_one(pool).await.unwrap()
}

fn declared(version: &str, yaml: &str) -> Vec<quality::files_layouts_release::DeclaredLayout> {
    declare(
        &LayoutIn {
            source: "entregas".into(),
            series: "planos".into(),
            yaml: yaml.into(),
        },
        &format!("configuration:{version}"),
        "2026-12-27T00:00:00Z",
    )
    .unwrap()
}

#[tokio::test]
async fn a_release_saves_its_layouts_once_applied_and_the_source_is_there() {
    let db = migrated().await;
    let pool = &db.pool;
    release(pool, "0.1.0", "pending_approval").await;
    keep(pool, "0.1.0", &declared("0.1.0", YAML)).await.unwrap();
    // Not applied yet, no source: nothing.
    assert!(apply(pool, None).await.unwrap().is_empty());
    sqlx::query("UPDATE quality.configuration_releases SET state = 'applied'")
        .execute(pool)
        .await
        .unwrap();
    assert!(apply(pool, None).await.unwrap().is_empty(), "no source yet");
    sqlx::query(
        "INSERT INTO quality.sources (name, driver, fields, secrets) \
         VALUES ('entregas', 'files', '{}', 'sealed:{}')",
    )
    .execute(pool)
    .await
    .unwrap();
    let saved = apply(pool, Some("entregas")).await.unwrap();
    assert_eq!(
        saved,
        vec![(
            "source/entregas/layout/planos/detalle/v1".to_string(),
            false
        )]
    );
    let (by, encoding): (String, String) = sqlx::query_as(
        "SELECT saved_by, layout->'encoding'->>'value' FROM quality.source_file_layouts
          WHERE source = 'entregas' AND series = 'planos' AND part = 'detalle'",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(
        (by.as_str(), encoding.as_str()),
        ("configuration:0.1.0", "ISO-8859-1")
    );
    assert_eq!(
        count(
            pool,
            "SELECT count(*) FROM quality.layout_changes WHERE saved_by = 'configuration:0.1.0'"
        )
        .await,
        1
    );
    // Again: the same fingerprint, nothing.
    assert!(apply(pool, None).await.unwrap().is_empty());
    // A later release with the same layout keeps it applied.
    release(pool, "0.1.1", "applied").await;
    keep(pool, "0.1.1", &declared("0.1.1", YAML)).await.unwrap();
    assert!(apply(pool, None).await.unwrap().is_empty());
    // A changed one saves again.
    let changed = YAML.replace("end: 9}", "end: 10}");
    release(pool, "0.1.2", "applied").await;
    keep(pool, "0.1.2", &declared("0.1.2", &changed))
        .await
        .unwrap();
    let saved = apply(pool, None).await.unwrap();
    assert_eq!(saved.len(), 1);
    assert!(saved[0].1, "replaced the saved one");
    // The source deleted (as files_source_delete does it), made anew: taken again.
    sqlx::query("UPDATE quality.declared_layouts SET applied = NULL WHERE source = 'entregas'")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM quality.source_file_layouts WHERE source = 'entregas'")
        .execute(pool)
        .await
        .unwrap();
    assert_eq!(apply(pool, None).await.unwrap().len(), 1);
}

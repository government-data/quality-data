//! A keyed extraction's read as the compiler plans it (decision 0109), on
//! an ephemeral PostgreSQL: an `upsert` by a version column reads the
//! version its cut's `fingerprint` job read of the source, as `cdc` does;
//! an `upsert` by a date field reads the days since its last load.
//! Synthetic names.

use chrono::NaiveDate;
use contracts::ModuleRegistry;
use quality::load_keyed::{
    planned_read, record, store_source_version, KeyedRead, KeyedRefused, SourceVersion,
};
use quality::mapping::Mapping;
use quality::module::QualityModule;
use quality_store::module_migrations::PgModuleMigrator;

const BY_VERSION: &str = "dataset: acc\nsource: acc\nkey: [Id]\n\
     from: { source: sqlserver, table: dbo.acc, load: { strategy: upsert, version: Version } }\n\
     fields:\n  Id: { column: id, type: number }\n  \
     Code: { column: code, type: text }\n";

const BY_DATE: &str = "dataset: acc\nsource: acc\nkey: [Id]\n\
     from: { source: sqlserver, table: dbo.acc, load: { strategy: upsert, field: Changed } }\n\
     fields:\n  Id: { column: id, type: number }\n  \
     Changed: { column: changed, type: date }\n";

fn day(d: &str) -> NaiveDate {
    d.parse().unwrap()
}

fn run(n: u8) -> uuid::Uuid {
    format!("0b9c6a1e-0000-4000-8000-0000000002{n:02}")
        .parse()
        .unwrap()
}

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

/// The cut's accepted load (its extract job, done) and, for `cut`'s
/// `fingerprint` job `n`, the source's version it read.
async fn cut_with_load(pool: &sqlx::PgPool, cut: &str, extract: u8) {
    sqlx::query(
        "INSERT INTO quality.cuts (dataset, cut, extract_job, due_at, state)
         VALUES ('acc', $1::date, $2, now(), 'done')",
    )
    .bind(cut)
    .bind(run(extract))
    .execute(pool)
    .await
    .unwrap();
}

async fn fingerprint_read(pool: &sqlx::PgPool, cut: &str, n: u8, current: i64) {
    sqlx::query(
        "INSERT INTO quality.job_reports (run, state, report, reported_by)
         VALUES ($1, 'done', '{}'::jsonb, 'test')",
    )
    .bind(run(n).to_string())
    .execute(pool)
    .await
    .unwrap();
    let mut tx = pool.begin().await.unwrap();
    store_source_version(
        &mut tx,
        run(n),
        ("acc", day(cut)),
        SourceVersion {
            current,
            min_valid: Some(0),
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

#[tokio::test]
async fn an_upsert_by_version_reads_from_the_last_loads_version_to_the_sources() {
    let db = db().await;
    let pool = &db.pool;
    let m = Mapping::parse(BY_VERSION).unwrap();
    let keyed = m.keyed().unwrap();
    assert_eq!(keyed.version, Some("Version"));

    // First cut: its fingerprint job read the source at 2000: whole, up to it.
    cut_with_load(pool, "2026-12-18", 1).await;
    fingerprint_read(pool, "2026-12-18", 11, 2000).await;
    let first = planned_read(pool, "acc", day("2026-12-18"), &keyed)
        .await
        .unwrap();
    assert_eq!(first, Ok(KeyedRead::Whole { to: Some(2000) }));
    record(pool, run(1), ("acc", day("2026-12-18")), first.unwrap())
        .await
        .unwrap();

    // Next cut: the source moved to 2020: only the versions in between.
    cut_with_load(pool, "2026-12-19", 2).await;
    fingerprint_read(pool, "2026-12-19", 12, 2020).await;
    assert_eq!(
        planned_read(pool, "acc", day("2026-12-19"), &keyed)
            .await
            .unwrap(),
        Ok(KeyedRead::Changes {
            from: 2000,
            to: 2020
        })
    );

    // No fingerprint job read the source for this cut: refused.
    assert_eq!(
        planned_read(pool, "acc", day("2026-12-20"), &keyed)
            .await
            .unwrap(),
        Err(KeyedRefused::NoVersion)
    );
}

#[tokio::test]
async fn an_upsert_by_date_reads_the_days_since_its_last_load() {
    let db = db().await;
    let pool = &db.pool;
    let m = Mapping::parse(BY_DATE).unwrap();
    let keyed = m.keyed().unwrap();
    cut_with_load(pool, "2026-12-18", 1).await;
    let first = planned_read(pool, "acc", day("2026-12-18"), &keyed)
        .await
        .unwrap();
    assert_eq!(first, Ok(KeyedRead::Whole { to: None }));
    record(pool, run(1), ("acc", day("2026-12-18")), first.unwrap())
        .await
        .unwrap();
    cut_with_load(pool, "2026-12-19", 2).await;
    assert_eq!(
        planned_read(pool, "acc", day("2026-12-19"), &keyed)
            .await
            .unwrap(),
        Ok(KeyedRead::Since {
            from: day("2026-12-18")
        })
    );
}

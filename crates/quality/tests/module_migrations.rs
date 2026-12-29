//! The quality module's migrations on PostgreSQL, through the module seam:
//! applied once after infrastructure's, idempotent, refused if changed.

use contracts::{Migration, Module, ModuleRegistry};
use quality::module::QualityModule;
use quality_store::module_migrations::{ModuleMigrationError, PgModuleMigrator};

async fn migrate(registry: &ModuleRegistry, pool: &quality_store::PgPool) -> Vec<String> {
    let mut migrator = PgModuleMigrator::load(pool).await.unwrap();
    registry.run_migrations(&mut migrator).unwrap();
    migrator.run(pool).await.unwrap()
}

#[tokio::test]
async fn the_module_schema_is_created_once() {
    let db = testkit::spawn_test_db().await;
    // The installer creates the queue's role before the migrations grant it.
    sqlx::query("CREATE ROLE qd_queue LOGIN")
        .execute(&db.pool)
        .await
        .unwrap();
    let registry = ModuleRegistry::new().register(QualityModule::default());
    assert_eq!(
        migrate(&registry, &db.pool).await,
        [
            "quality::0001_baseline",
            "quality::0002_source_databases",
            "quality::0003_cut_origins",
            "quality::0004_load_ranges",
            "quality::0005_campaign_withdrawn",
            "quality::0006_campaign_progress_job",
            "quality::0007_advisor_delegations",
            "quality::0008_source_seed_events",
            "quality::0009_owners",
            "quality::0010_map_form",
            "quality::0011_map_discards",
            "quality::0012_dataset_deletions",
            "quality::0013_jobs_without_engine",
            "quality::0014_key_checks",
            "quality::0015_file_sources",
            "quality::0016_files_rows_and_deletions",
            "quality::0017_files_by_name",
            "quality::0018_files_locations",
            "quality::0019_files_picks_source",
            "quality::0020_dataset_buckets",
            "quality::0021_files_sets",
            "quality::0022_file_events",
            "quality::0023_load_monitoring",
            "quality::0024_load_empty_verdict",
            "quality::0025_notifications",
            "quality::0026_reference_refusals",
            "quality::0027_release_sources",
            "quality::0028_load_measures",
            "quality::0029_retired_layers_buckets",
            "quality::0030_retired_buckets_namespace",
            "quality::0031_process_forgets",
            "quality::0032_layout_changes",
            "quality::0033_declared_layouts",
            "quality::0034_file_checker_and_cut_request",
            "quality::0035_cut_wait_until",
            "quality::0036_source_engines",
            "quality::0037_source_engine_unread",
            "quality::0038_setup_forgets",
            "quality::0039_config_stages",
        ]
    );
    assert_eq!(migrate(&registry, &db.pool).await, Vec::<String>::new());

    // One organisation (decisions 0076 and 0101): no row-level security but
    // the queue's own on its jobs (decision 0066), not forced on the owner.
    let secured: Vec<(String, bool)> = sqlx::query_as(
        "SELECT oid::regclass::text, relforcerowsecurity FROM pg_class \
          WHERE relnamespace = 'quality'::regnamespace AND relrowsecurity",
    )
    .fetch_all(&db.pool)
    .await
    .unwrap();
    assert_eq!(secured, [("quality.jobs".to_string(), false)]);
    sqlx::query("INSERT INTO quality.jobs (kind, dataset) VALUES ('evaluate', 'clientes')")
        .execute(&db.pool)
        .await
        .unwrap();
}

/// A module whose first migration changed after it was applied.
struct Edited(&'static str);

impl Module for Edited {
    fn name(&self) -> &'static str {
        "edited"
    }
    fn migrations(&self) -> Vec<Migration> {
        vec![Migration::new("0001_a", self.0)]
    }
}

#[tokio::test]
async fn a_migration_changed_after_it_was_applied_is_refused() {
    let db = testkit::spawn_test_db().await;
    migrate(
        &ModuleRegistry::new().register(Edited("CREATE TABLE a (b int);")),
        &db.pool,
    )
    .await;
    let migrator = PgModuleMigrator::load(&db.pool).await.unwrap();
    let changed = migrator.verify([("edited::0001_a".to_string(), "CREATE TABLE a (b bigint);")]);
    assert!(matches!(changed, Err(ModuleMigrationError::Changed { id }) if id == "edited::0001_a"));
    assert!(migrator
        .verify([("edited::0001_a".to_string(), "CREATE TABLE a (b int);")])
        .is_ok());
}

/// Two processes starting together (bootstrap-admin and serve, or two
/// replicas) apply each migration once.
#[tokio::test]
async fn two_processes_migrating_together_apply_each_migration_once() {
    let db = testkit::spawn_test_db().await;
    sqlx::query("CREATE ROLE qd_queue LOGIN")
        .execute(&db.pool)
        .await
        .unwrap();
    let run = || async {
        let mut migrator = PgModuleMigrator::load(&db.pool).await.unwrap();
        ModuleRegistry::new()
            .register(QualityModule::default())
            .run_migrations(&mut migrator)
            .unwrap();
        migrator.run(&db.pool).await.unwrap()
    };
    let (a, b) = tokio::join!(run(), run());
    let mut applied: Vec<String> = a.into_iter().chain(b).collect();
    applied.sort();
    assert_eq!(
        applied,
        [
            "quality::0001_baseline",
            "quality::0002_source_databases",
            "quality::0003_cut_origins",
            "quality::0004_load_ranges",
            "quality::0005_campaign_withdrawn",
            "quality::0006_campaign_progress_job",
            "quality::0007_advisor_delegations",
            "quality::0008_source_seed_events",
            "quality::0009_owners",
            "quality::0010_map_form",
            "quality::0011_map_discards",
            "quality::0012_dataset_deletions",
            "quality::0013_jobs_without_engine",
            "quality::0014_key_checks",
            "quality::0015_file_sources",
            "quality::0016_files_rows_and_deletions",
            "quality::0017_files_by_name",
            "quality::0018_files_locations",
            "quality::0019_files_picks_source",
            "quality::0020_dataset_buckets",
            "quality::0021_files_sets",
            "quality::0022_file_events",
            "quality::0023_load_monitoring",
            "quality::0024_load_empty_verdict",
            "quality::0025_notifications",
            "quality::0026_reference_refusals",
            "quality::0027_release_sources",
            "quality::0028_load_measures",
            "quality::0029_retired_layers_buckets",
            "quality::0030_retired_buckets_namespace",
            "quality::0031_process_forgets",
            "quality::0032_layout_changes",
            "quality::0033_declared_layouts",
            "quality::0034_file_checker_and_cut_request",
            "quality::0035_cut_wait_until",
            "quality::0036_source_engines",
            "quality::0037_source_engine_unread",
            "quality::0038_setup_forgets",
            "quality::0039_config_stages",
        ]
    );
}

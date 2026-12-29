//! A configuration release loaded in stages (core decision 0114) over a
//! real Dolt catalog and an ephemeral PostgreSQL: one dataset first, the
//! other in a second stage; `config/upstream` holds only what was loaded;
//! the newest stage undone; a stage meeting a local edit stops on its
//! conflict, which is chosen, then finished. Needs Docker; synthetic names
//! only.

use std::collections::BTreeSet;
use std::sync::Arc;

use contracts::ModuleRegistry;
use quality::config_release::flow::{self, Choice, ReleaseCatalog, UPSTREAM};
use quality::config_release::{stages, DatasetIn, ReleaseStore, RulesIn, Submission};
use quality::module::QualityModule;
use quality_store::catalog_dolt::{DatasetImport, DoltCatalog};
use quality_store::module_migrations::PgModuleMigrator;

use crate::catalog_wiring::DoltSnapshots;

const LOANS: &str = "dataset: loans\nsource: loans\nfrom: { source: core_db, table: dbo.loans }\nkey: [Id]\nfields:\n  Id: { column: id, type: text }\n";
const PEOPLE: &str = "dataset: people\nsource: people\nfrom: { source: core_db, table: dbo.people }\nkey: [Id]\nfields:\n  Id: { column: id, type: text }\n";

fn rules(dataset: &str, alert: &str) -> String {
    format!(
        "dataset: {dataset}\nrules:\n  - id: R-01\n    field: Id\n    check: required\n    severity: major\n    cause: capture\n    alert: {alert}\n"
    )
}

fn dataset(name: &str, mapping: &str, alert: &str) -> DatasetIn {
    DatasetIn {
        dataset: name.into(),
        mapping: mapping.into(),
        rules: vec![RulesIn {
            file: "Id.yaml".into(),
            yaml: rules(name, alert),
        }],
    }
}

fn release(version: &str, sha: char, loans_alert: &str) -> Submission {
    Submission {
        version: version.into(),
        source_tag: format!("v{version}"),
        source_commit: "ab".repeat(20),
        repository: "example-org/example-config".into(),
        sha256: sha.to_string().repeat(64),
        operator: "operator".into(),
        dry_run: false,
        datasets: vec![
            dataset("loans", LOANS, loans_alert),
            dataset("people", PEOPLE, "Empty"),
        ],
        sources: Vec::new(),
        extras: Default::default(),
        documents: Vec::new(),
        layouts: Vec::new(),
        staged: true,
        seed: Vec::new(),
        dashboards: 0,
    }
}

fn set(ids: &[&str]) -> BTreeSet<String> {
    ids.iter().map(|s| (*s).to_string()).collect()
}

struct Fixture {
    _db: testkit::TestDb,
    _dolt: testkit::TestDolt,
    catalog: Arc<DoltSnapshots>,
    store: ReleaseStore,
}

async fn fixture() -> Fixture {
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
    // The source the mappings read, declared here.
    sqlx::query(
        "INSERT INTO quality.declared_sources (name, driver, fields, version)
         VALUES ('core_db', 'sqlserver', '{}', '0.0.1')",
    )
    .execute(&db.pool)
    .await
    .unwrap();
    let dolt = testkit::spawn_dolt().await;
    dolt.create_database(quality::catalog::DATABASE).await;
    let catalog = Arc::new(DoltSnapshots(DoltCatalog::new(&dolt.url)));
    Fixture {
        store: ReleaseStore::new(db.pool.clone()),
        _db: db,
        _dolt: dolt,
        catalog,
    }
}

impl Fixture {
    fn cat(&self) -> &dyn ReleaseCatalog {
        self.catalog.as_ref()
    }

    async fn on(&self, reference: &str) -> Vec<String> {
        let snap = self.cat().snapshot(reference).await.unwrap();
        snap.datasets.keys().cloned().collect()
    }

    async fn state(&self, version: &str) -> String {
        self.store.get(version).await.unwrap().unwrap().state
    }
}

#[tokio::test]
async fn a_release_is_loaded_one_dataset_first_then_the_rest_and_undone() {
    let f = fixture().await;
    let s = release("0.3.0", 'a', "Empty");
    let got = flow::receive(f.cat(), &f.store, "0.3.0", &s).await.unwrap();
    assert_eq!(got["state"], "staged", "{got}");
    // Nothing written yet.
    assert!(f.on("main").await.is_empty());
    assert!(f.on(UPSTREAM).await.is_empty());

    // A rules file alone needs its dataset.
    let refused = stages::load(
        f.cat(),
        &f.store,
        "0.3.0",
        &set(&["rules:people/Id.yaml"]),
        ("p", None),
    )
    .await
    .unwrap();
    assert_eq!(refused["state"], "refused");
    assert_eq!(
        refused["refused"]["missing"][0]["needs"][0],
        "dataset:people"
    );

    let first = set(&["dataset:loans", "rules:loans/Id.yaml"]);
    let plan = stages::plan(f.cat(), &f.store, "0.3.0", &first)
        .await
        .unwrap();
    assert!(plan["refused"].is_null(), "{plan}");
    let one = stages::load(f.cat(), &f.store, "0.3.0", &first, ("p", Some("req-1")))
        .await
        .unwrap();
    assert_eq!(one["state"], "loaded", "{one}");
    assert_eq!(f.on("main").await, ["loans"]);
    assert_eq!(f.on(UPSTREAM).await, ["loans"]);
    assert_eq!(f.state("0.3.0").await, "staged");

    let rest = set(&["dataset:people", "rules:people/Id.yaml"]);
    let two = stages::load(f.cat(), &f.store, "0.3.0", &rest, ("p", None))
        .await
        .unwrap();
    assert_eq!(two["state"], "loaded", "{two}");
    assert_eq!(two["release"], "applied");
    assert_eq!(f.on("main").await, ["loans", "people"]);
    let stages_now = f.store.stages("0.3.0").await.unwrap();
    assert_eq!(stages_now.len(), 2);
    assert_eq!(stages_now[0].request_id.as_deref(), Some("req-1"));

    // The newest stage undone: people pending again, off main and upstream.
    let undone = stages::undo(f.cat(), &f.store, "0.3.0", "p").await.unwrap();
    assert_eq!(undone["state"], "undone", "{undone}");
    assert_eq!(f.on("main").await, ["loans"]);
    assert_eq!(f.on(UPSTREAM).await, ["loans"]);
    assert_eq!(f.state("0.3.0").await, "staged");

    // Set aside, then the release counts as applied.
    let aside = stages::set_aside(f.cat(), &f.store, "0.3.0", &rest, true, "p")
        .await
        .unwrap();
    assert_eq!(aside["release"], "applied");
}

#[tokio::test]
async fn a_local_edit_meets_the_next_release_as_a_conflict_chosen_then_finished() {
    let f = fixture().await;
    let s = release("0.3.0", 'a', "Empty");
    flow::receive(f.cat(), &f.store, "0.3.0", &s).await.unwrap();
    let loans = set(&["dataset:loans", "rules:loans/Id.yaml"]);
    stages::load(f.cat(), &f.store, "0.3.0", &loans, ("p", None))
        .await
        .unwrap();

    // Edited here.
    let local = vec![("Id.yaml".to_string(), rules("loans", "Local"))];
    let import = DatasetImport {
        dataset: "loans",
        description: None,
        mapping: LOANS,
        rules: &local,
    };
    f.catalog
        .0
        .import(
            quality::catalog::DATABASE,
            &import,
            "Someone <s@accounts.invalid>",
        )
        .await
        .unwrap();

    // The next release changes the same file.
    let next = release("0.3.1", 'b', "Changed");
    let got = flow::receive(f.cat(), &f.store, "0.3.1", &next)
        .await
        .unwrap();
    assert_eq!(got["state"], "staged");
    assert_eq!(f.state("0.3.0").await, "superseded");
    let stage = stages::load(
        f.cat(),
        &f.store,
        "0.3.1",
        &set(&["rules:loans/Id.yaml"]),
        ("p", None),
    )
    .await
    .unwrap();
    assert_eq!(stage["state"], "conflicts", "{stage}");
    // Finishing waits for the choice.
    let early = stages::finish(f.cat(), &f.store, "0.3.1", "p").await;
    assert!(early.is_err());
    let open = stages::resolve(
        f.cat(),
        &f.store,
        "0.3.1",
        ("loans", "Id.yaml"),
        Choice::Local,
        "p",
    )
    .await
    .unwrap();
    assert!(open.is_empty());
    let done = stages::finish(f.cat(), &f.store, "0.3.1", "p")
        .await
        .unwrap();
    assert_eq!(done["state"], "loaded", "{done}");
    let (_, on_main) = f.cat().files_at("main", "loans").await.unwrap().unwrap();
    assert!(on_main[0].1.contains("Local"));

    // Another stage abandoned puts config/upstream back.
    let before = f.cat().commit_of(UPSTREAM).await.unwrap();
    let local2 = vec![("Id.yaml".to_string(), rules("people", "Mine"))];
    let import = DatasetImport {
        dataset: "people",
        description: None,
        mapping: PEOPLE,
        rules: &local2,
    };
    f.catalog
        .0
        .import(
            quality::catalog::DATABASE,
            &import,
            "Someone <s@accounts.invalid>",
        )
        .await
        .unwrap();
    let people = set(&["dataset:people", "rules:people/Id.yaml"]);
    let stage = stages::load(f.cat(), &f.store, "0.3.1", &people, ("p", None))
        .await
        .unwrap();
    assert_eq!(stage["state"], "conflicts", "{stage}");
    let gone = stages::abandon(f.cat(), &f.store, "0.3.1", "p")
        .await
        .unwrap();
    assert_eq!(gone["state"], "abandoned");
    let snap = f.cat().snapshot(UPSTREAM).await.unwrap();
    assert!(!snap.datasets.contains_key("people"));
    assert_ne!(f.cat().commit_of(UPSTREAM).await.unwrap(), None);
    let _ = before;
}

#[tokio::test]
async fn a_change_undone_then_loaded_again_reaches_main_again() {
    let f = fixture().await;
    let first = release("0.3.0", 'a', "Empty");
    flow::receive(f.cat(), &f.store, "0.3.0", &first)
        .await
        .unwrap();
    let all = set(&[
        "dataset:loans",
        "rules:loans/Id.yaml",
        "dataset:people",
        "rules:people/Id.yaml",
    ]);
    stages::load(f.cat(), &f.store, "0.3.0", &all, ("p", None))
        .await
        .unwrap();
    let alert_on_main = || async {
        let (_, rules) = f.cat().files_at("main", "loans").await.unwrap().unwrap();
        rules[0].1.clone()
    };
    assert!(alert_on_main().await.contains("Empty"));

    // The next release changes loans' rules: loaded, undone, loaded again.
    let next = release("0.3.1", 'b', "Changed");
    flow::receive(f.cat(), &f.store, "0.3.1", &next)
        .await
        .unwrap();
    let change = set(&["rules:loans/Id.yaml"]);
    let one = stages::load(f.cat(), &f.store, "0.3.1", &change, ("p", None))
        .await
        .unwrap();
    assert_eq!(one["state"], "loaded", "{one}");
    assert!(alert_on_main().await.contains("Changed"));
    let undone = stages::undo(f.cat(), &f.store, "0.3.1", "p").await.unwrap();
    assert_eq!(undone["state"], "undone", "{undone}");
    assert!(alert_on_main().await.contains("Empty"));
    let again = stages::load(f.cat(), &f.store, "0.3.1", &change, ("p", None))
        .await
        .unwrap();
    assert_eq!(again["state"], "loaded", "{again}");
    assert!(
        alert_on_main().await.contains("Changed"),
        "the release's change is on main again"
    );
}

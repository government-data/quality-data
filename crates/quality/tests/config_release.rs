//! An entity's configuration release in the core (decision 0096), over an
//! ephemeral PostgreSQL and a catalog in memory: an empty catalog takes it
//! on `main`; otherwise it is a draft with its conflicts, chosen, then
//! approved whole; a newer release supersedes a draft; a release that does
//! not compile, or the same version with other bytes, is refused; a dry
//! run writes nothing. Synthetic names only.

use std::sync::Mutex;

use contracts::ModuleRegistry;
use quality::catalog::DatasetMapping;
use quality::config_release::flow::{self, Choice, FlowError, Landing, ReleaseCatalog};
use quality::config_release::{
    CampaignIn, Conflict, DatasetIn, Extras, ReleaseStore, RulesIn, ScheduleIn, SourceIn,
    Submission,
};
use quality::module::QualityModule;
use quality_store::module_migrations::PgModuleMigrator;

const LOANS: &str =
    "dataset: loans\nsource: loans\nfrom: { source: core_db, table: dbo.loans }\nkey: [Id]\nfields:\n  Id: { column: id, type: text }\n";
const RULES: &str = "dataset: loans\nrules:\n  - id: L-01\n    field: Id\n    check: required\n    severity: major\n    cause: capture\n    alert: Empty\n";
const BROKEN: &str = "dataset: loans\nrules:\n  - id: L-02\n    field: Nope\n    check: required\n    severity: major\n    cause: capture\n    alert: Empty\n";

/// `main` and the steps a release took, in memory.
#[derive(Default)]
struct Memory {
    main: Mutex<Vec<DatasetMapping>>,
    conflicts: Mutex<Vec<Conflict>>,
    steps: Mutex<Vec<String>>,
}

impl Memory {
    fn step(&self, s: String) {
        self.steps.lock().unwrap().push(s);
    }
    fn steps(&self) -> Vec<String> {
        self.steps.lock().unwrap().clone()
    }
}

#[async_trait::async_trait]
impl ReleaseCatalog for Memory {
    async fn mappings(&self) -> Result<Vec<DatasetMapping>, String> {
        Ok(self.main.lock().unwrap().clone())
    }
    async fn files_at(
        &self,
        r: &str,
        d: &str,
    ) -> Result<Option<(String, Vec<(String, String)>)>, String> {
        let on_main = self.main.lock().unwrap().iter().any(|m| m.dataset == d);
        Ok((on_main || r != "main")
            .then(|| (LOANS.to_string(), vec![("Id.yaml".into(), RULES.into())])))
    }
    async fn write_upstream(&self, s: &Submission, _: &str, _: &str) -> Result<String, String> {
        self.step(format!("upstream {}", s.version));
        Ok(format!("up-{}", s.version))
    }
    async fn upstream_to_main(&self, v: &str, _: &str, _: &str) -> Result<Landing, String> {
        self.step(format!("main {v}"));
        Ok(Landing::Main(format!("main-{v}")))
    }
    async fn release_draft(
        &self,
        v: &str,
        _: &str,
        _: &str,
    ) -> Result<(String, Vec<Conflict>), String> {
        self.step(format!("draft {v}"));
        Ok((format!("draft-{v}"), self.conflicts.lock().unwrap().clone()))
    }
    async fn resolve(
        &self,
        v: &str,
        d: &str,
        f: &str,
        body: Option<&str>,
        _: &str,
    ) -> Result<Option<String>, String> {
        self.step(format!("resolve {v} {d}/{f} {}", body.is_some()));
        Ok(Some("c".into()))
    }
    async fn approve(&self, v: &str, _: &str, _: &str) -> Result<Landing, String> {
        self.step(format!("approve {v}"));
        Ok(Landing::Main(format!("approved-{v}")))
    }
    async fn discard(&self, v: &str) -> Result<bool, String> {
        self.step(format!("discard {v}"));
        Ok(true)
    }
    async fn restore(&self, v: &str, landed: &str, _: &str) -> Result<Option<String>, String> {
        self.step(format!("restore {v} {landed}"));
        Ok(Some(format!("restored-{v}")))
    }
}

fn submission(version: &str, sha: char, rules: &str) -> Submission {
    Submission {
        version: version.into(),
        source_tag: format!("v{version}"),
        source_commit: "ab".repeat(20),
        repository: "example-org/example-config".into(),
        sha256: sha.to_string().repeat(64),
        operator: "operator".into(),
        dry_run: false,
        sources: Vec::new(),
        extras: Default::default(),
        documents: Vec::new(),
        layouts: Vec::new(),
        datasets: vec![DatasetIn {
            dataset: "loans".into(),
            mapping: LOANS.into(),
            rules: vec![RulesIn {
                file: "Id.yaml".into(),
                yaml: rules.into(),
            }],
        }],
        staged: false,
        seed: Vec::new(),
        dashboards: 0,
    }
}

async fn store() -> (testkit::TestDb, ReleaseStore) {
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
    let store = ReleaseStore::new(db.pool.clone());
    (db, store)
}

#[tokio::test]
async fn a_release_lands_as_a_draft_is_chosen_approved_and_restored() {
    let (_db, store) = store().await;
    let catalog = Memory::default();

    // An empty catalog: straight to main.
    let a = flow::receive(&catalog, &store, "0.1.0", &submission("0.1.0", 'a', RULES))
        .await
        .unwrap();
    assert_eq!(a["state"], "applied");
    assert_eq!(a["main_commit"], "main-0.1.0");
    assert_eq!(a["missing_sources"], serde_json::json!(["core_db"]));
    // The same bytes again: where it is, nothing written again.
    let again = flow::receive(&catalog, &store, "0.1.0", &submission("0.1.0", 'a', RULES))
        .await
        .unwrap();
    assert_eq!(again["state"], "applied");
    assert_eq!(catalog.steps(), ["upstream 0.1.0", "main 0.1.0"]);
    // Other bytes: refused.
    let other = flow::receive(&catalog, &store, "0.1.0", &submission("0.1.0", 'b', RULES))
        .await
        .unwrap();
    assert_eq!(other["state"], "refused");

    // A catalog with a dataset: a draft, with its conflict.
    catalog.main.lock().unwrap().push(DatasetMapping {
        dataset: "loans".into(),
        yaml: LOANS.into(),
    });
    *catalog.conflicts.lock().unwrap() = vec![Conflict {
        dataset: "loans".into(),
        file: "Id.yaml".into(),
        exported: false,
    }];
    let b = flow::receive(&catalog, &store, "0.2.0", &submission("0.2.0", 'c', RULES))
        .await
        .unwrap();
    assert_eq!(b["state"], "pending_approval");
    assert_eq!(b["conflicts"][0]["file"], "Id.yaml");
    let open = flow::approve(&catalog, &store, "0.2.0", "steward")
        .await
        .unwrap_err();
    assert_eq!(open, FlowError::Refused("conflicts_open"));

    // A newer release supersedes it.
    *catalog.conflicts.lock().unwrap() = vec![Conflict {
        dataset: "loans".into(),
        file: "Id.yaml".into(),
        exported: false,
    }];
    flow::receive(&catalog, &store, "0.3.0", &submission("0.3.0", 'd', RULES))
        .await
        .unwrap();
    assert_eq!(
        store.get("0.2.0").await.unwrap().unwrap().state,
        "superseded"
    );
    assert!(catalog.steps().contains(&"discard 0.2.0".to_string()));

    // Chosen, approved whole.
    let left = flow::resolve(
        &catalog,
        &store,
        "0.3.0",
        ("loans", "Id.yaml"),
        Choice::Release,
        "steward",
    )
    .await
    .unwrap();
    assert!(left.is_empty());
    let main = flow::approve(&catalog, &store, "0.3.0", "steward")
        .await
        .unwrap();
    assert_eq!(main, "approved-0.3.0");
    let r = store.get("0.3.0").await.unwrap().unwrap();
    assert_eq!(
        (r.state.as_str(), r.decided_by.as_deref()),
        ("applied", Some("steward"))
    );

    // Restored by a forward commit.
    flow::restore(&catalog, &store, "0.3.0", "steward")
        .await
        .unwrap();
    assert_eq!(store.get("0.3.0").await.unwrap().unwrap().state, "restored");
    assert!(catalog
        .steps()
        .contains(&"restore 0.3.0 approved-0.3.0".to_string()));
}

#[tokio::test]
async fn a_release_that_does_not_compile_or_a_dry_run_reaches_no_branch() {
    let (_db, store) = store().await;
    let catalog = Memory::default();
    let r = flow::receive(&catalog, &store, "0.1.0", &submission("0.1.0", 'a', BROKEN))
        .await
        .unwrap();
    assert_eq!(r["state"], "refused");
    assert!(r["reason"].as_str().unwrap().contains("Id.yaml"), "{r}");
    assert_eq!(store.get("0.1.0").await.unwrap().unwrap().state, "refused");
    let mut dry = submission("0.2.0", 'b', RULES);
    dry.dry_run = true;
    let checked = flow::receive(&catalog, &store, "0.2.0", &dry)
        .await
        .unwrap();
    assert_eq!(checked["state"], "checked");
    assert!(store.get("0.2.0").await.unwrap().is_none());
    assert!(
        catalog.steps().is_empty(),
        "nothing written: {:?}",
        catalog.steps()
    );
}

#[tokio::test]
async fn main_is_checked_once_per_platform_version() {
    let (_db, store) = store().await;
    let catalog = Memory::default();
    catalog.main.lock().unwrap().push(DatasetMapping {
        dataset: "loans".into(),
        yaml: LOANS.into(),
    });
    assert!(flow::check_main(&catalog, &store, "0.1.0").await.unwrap());
    assert!(!flow::check_main(&catalog, &store, "0.1.0").await.unwrap());
    let check = store.last_check().await.unwrap().unwrap();
    assert_eq!(check["platform_version"], "0.1.0");
    assert_eq!(check["problems"], serde_json::json!([]));
}

#[tokio::test]
async fn a_release_declares_its_sources_and_a_saved_one_is_left_alone() {
    let (db, store) = store().await;
    let catalog = Memory::default();
    let mut s = submission("0.1.0", 'a', RULES);
    s.sources = vec![
        SourceIn {
            name: "core_db".into(),
            yaml: "driver: sqlserver\nfields:\n  database: core\n  port: 1433\n".into(),
        },
        SourceIn {
            name: "crm".into(),
            yaml: "driver: postgres\n".into(),
        },
    ];
    let mut dry = s.clone();
    dry.dry_run = true;
    let checked = flow::receive(&catalog, &store, "0.1.0", &dry)
        .await
        .unwrap();
    assert_eq!(
        checked["declared_sources"],
        serde_json::json!(["core_db", "crm"])
    );
    assert!(quality::source_store::declared(&db.pool)
        .await
        .unwrap()
        .is_empty());
    flow::receive(&catalog, &store, "0.1.0", &s).await.unwrap();
    let found = quality::source_store::declared(&db.pool).await.unwrap();
    assert_eq!(found.len(), 2);
    assert_eq!(found[0].fields["port"], "1433");
    assert_eq!(found[0].version, "0.1.0");
    sqlx::query(
        "INSERT INTO quality.sources (name, driver, secrets) VALUES ('crm', 'postgres', 'x')",
    )
    .execute(&db.pool)
    .await
    .unwrap();
    let found = quality::source_store::declared(&db.pool).await.unwrap();
    assert_eq!(
        found.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(),
        ["core_db"]
    );
}

fn with_extras(mut s: Submission) -> Submission {
    s.extras = Extras {
        campaigns: vec![CampaignIn {
            name: "first".into(),
            yaml: "name: First\ndatasets: [loans]\nrules: { kind: marked, dimensions: [] }\n\
                   owners: { kind: all }\nstarts_on: 2026-12-07\nends_on: 2027-06-06\n\
                   goal: { kind: close_percent, target: 50 }\nschedule: { every: weekly, \
                   weeks: 1, weekday: 1, time: \"07:00\", timezone: America/Bogota, \
                   after_cut: false }\n"
                .into(),
        }],
        schedules: vec![ScheduleIn {
            name: "loans-weekly".into(),
            yaml: "cron: \"0 5 * * 1\"\nfires: cut\ndataset: loans\nrerun: block\n".into(),
        }],
    };
    s
}

#[tokio::test]
async fn a_release_makes_its_campaigns_and_schedules_once_on_main() {
    let (db, store) = store().await;
    let catalog = Memory::default();
    let mut dry = with_extras(submission("0.1.0", 'a', RULES));
    dry.dry_run = true;
    let checked = flow::receive(&catalog, &store, "0.1.0", &dry)
        .await
        .unwrap();
    assert_eq!(checked["campaigns"], serde_json::json!(["first"]));
    assert_eq!(checked["schedules"], serde_json::json!(["loans-weekly"]));

    let a = flow::receive(
        &catalog,
        &store,
        "0.1.0",
        &with_extras(submission("0.1.0", 'a', RULES)),
    )
    .await
    .unwrap();
    assert_eq!(a["state"], "applied");
    assert_eq!(a["campaigns_made"], serde_json::json!(["First"]));
    assert_eq!(a["schedules_made"], serde_json::json!(["loans-weekly"]));
    let (state, by): (String, String) =
        sqlx::query_as("SELECT state, created_by FROM quality.campaigns WHERE name = 'First'")
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(state, "draft");
    assert!(by.starts_with("Configuration 0.1.0"), "{by}");

    // The next release, a draft: approved, nothing made twice.
    catalog.main.lock().unwrap().push(DatasetMapping {
        dataset: "loans".into(),
        yaml: LOANS.into(),
    });
    let b = flow::receive(
        &catalog,
        &store,
        "0.2.0",
        &with_extras(submission("0.2.0", 'c', RULES)),
    )
    .await
    .unwrap();
    assert_eq!(b["state"], "pending_approval");
    flow::approve(&catalog, &store, "0.2.0", "steward")
        .await
        .unwrap();
    let counts: (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM quality.campaigns), (SELECT count(*) FROM quality.schedules)",
    )
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(counts, (1, 1));
}

#[tokio::test]
async fn a_release_never_moves_a_datasets_layers_to_another_bucket() {
    let (db, store) = store().await;
    sqlx::query("INSERT INTO quality.dataset_buckets (dataset, bucket) VALUES ('loans', 'data-a')")
        .execute(&db.pool)
        .await
        .unwrap();
    let catalog = Memory::default();
    // Its mapping names no bucket: `qd-lake`, not where its layers live.
    let r = flow::receive(&catalog, &store, "0.1.0", &submission("0.1.0", 'a', RULES))
        .await
        .unwrap();
    assert_eq!(r["state"], "refused");
    assert!(
        r["reason"]
            .as_str()
            .unwrap()
            .contains("loans/mapping.yaml: bucket_fixed"),
        "{r}"
    );
    assert!(catalog.steps().is_empty(), "{:?}", catalog.steps());
    // The same bucket is taken.
    let mut same = submission("0.2.0", 'b', RULES);
    same.datasets[0].mapping = format!("{LOANS}bucket: data-a\n");
    let r = flow::receive(&catalog, &store, "0.2.0", &same)
        .await
        .unwrap();
    assert_ne!(r["state"], "refused", "{r}");
}

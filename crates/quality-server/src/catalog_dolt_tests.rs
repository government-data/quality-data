//! The map form and the export to the entity's configuration (decision
//! 0111) over a real Dolt catalog and an ephemeral PostgreSQL: a table
//! published from the form lands on `main`, a form save changes it there;
//! a release applied, then edited here, is listed in "Cambios por
//! exportar", exported as a `.zip` whose patch carries the edit; the next
//! release bringing the old file marks it "exported, not merged yet"
//! without blocking the approval, and one bringing the edit leaves nothing
//! to export. Needs Docker; synthetic names only.

use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::{Extension, Router};
use contracts::{Access, AuditEntry, AuditTrail, Caller, ModuleRegistry};
use quality::config_release::flow::{self, ReleaseCatalog};
use quality::config_release::{DatasetIn, ReleaseStore, RulesIn, Submission};
use quality::map_form::choices::{Choices, ColumnChoice};
use quality::map_form::editor::changes::ChangeIn;
use quality::map_form::editor::save::{save, SaveBody};
use quality::map_form::publish::{publish, Ports};
use quality::map_form::sample;
use quality::module::QualityModule;
use quality::proposal::{ColumnProfile, Looks, Patterns, TableProfile};
use quality_store::catalog_dolt::DoltCatalog;
use quality_store::module_migrations::PgModuleMigrator;
use serde_json::Value;
use tower::ServiceExt;

use crate::catalog_wiring::DoltSnapshots;

const LOANS: &str = "dataset: loans\nsource: loans\nfrom: { source: core_db, table: dbo.loans }\nkey: [Id]\nfields:\n  Id: { column: id, type: text }\n";
const RULES: &str = "dataset: loans\nrules:\n  - id: L-01\n    field: Id\n    check: required\n    severity: major\n    cause: capture\n    alert: Empty\n";

struct Everything;

impl Access for Everything {
    fn can(&self, _: &str, _: &str) -> bool {
        true
    }
    fn can_some(&self, _: &str) -> bool {
        true
    }
}

#[derive(Default)]
struct Trail(Mutex<Vec<String>>);

#[async_trait::async_trait]
impl AuditTrail for Trail {
    async fn record(&self, _: &Caller, e: &AuditEntry) -> Result<(), String> {
        self.0.lock().unwrap().push(e.resource.clone());
        Ok(())
    }
}

fn steward(trail: Arc<Trail>) -> Caller {
    Caller::new(
        "00000000-0000-4000-8000-000000000001".into(),
        None,
        "127.0.0.1".into(),
        None,
        Arc::new(Everything),
        trail,
    )
}

struct Fixture {
    _db: testkit::TestDb,
    _dolt: testkit::TestDolt,
    pool: quality_store::PgPool,
    catalog: Arc<DoltSnapshots>,
    store: ReleaseStore,
    trail: Arc<Trail>,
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
    let dolt = testkit::spawn_dolt().await;
    dolt.create_database(quality::catalog::DATABASE).await;
    let catalog = Arc::new(DoltSnapshots(DoltCatalog::new(&dolt.url)));
    Fixture {
        pool: db.pool.clone(),
        store: ReleaseStore::new(db.pool.clone()),
        _db: db,
        _dolt: dolt,
        catalog,
        trail: Arc::new(Trail::default()),
    }
}

fn column(name: &str, declared: &str) -> ColumnProfile {
    ColumnProfile {
        name: name.into(),
        declared_type: declared.into(),
        nullable: false,
        primary_key: name == "client_id",
        empty: 0,
        distinct: 1000,
        min_length: Some(1),
        max_length: Some(20),
        looks: Looks::default(),
        owner_keys: None,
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

impl Fixture {
    /// Publishes `clients` from a kept sample, as the form does.
    async fn publish_clients(&self) {
        let job: uuid::Uuid = sqlx::query_scalar(
            "INSERT INTO quality.jobs (kind, dataset, state) VALUES ('map', 'clients', 'done')
             RETURNING id",
        )
        .fetch_one(&self.pool)
        .await
        .unwrap();
        let profile = TableProfile {
            source: "core".into(),
            table: "public.clients".into(),
            row_estimate: Some(1000),
            sampled: 1000,
            columns: vec![column("client_id", "INTEGER"), column("name", "VARCHAR")],
        };
        sample::keep(&self.pool, job, "clients", &profile)
            .await
            .unwrap();
        // Its key checked, as the form waits for (a key is published only
        // once its check ended).
        sqlx::query(
            "WITH c AS (INSERT INTO quality.jobs (kind, state, parameters, finished_at)
                 VALUES ('records', 'done',
                         jsonb_build_object('check', 'key', 'map', $1::text,
                                            'key', '[\"client_id\"]'::jsonb), now())
                 RETURNING id)
             INSERT INTO quality.key_checks (job, records, keyless, repeated_keys, repeated_records)
             SELECT id, 1000, 0, 0, 0 FROM c",
        )
        .bind(job.to_string())
        .execute(&self.pool)
        .await
        .unwrap();
        let choices = Choices {
            dashboard: true,
            key: vec!["client_id".into()],
            negatives: Vec::new(),
            columns: ["client_id", "name"]
                .iter()
                .map(|c| ColumnChoice {
                    column: (*c).into(),
                    ..ColumnChoice::default()
                })
                .collect(),
            accuracy: true,
            timeliness: true,
            owners_field: None,
            bucket: None,
            load: None,
        };
        let patterns = Patterns::default();
        let ports = Ports {
            pool: &self.pool,
            drafts: self.catalog.as_ref(),
            catalog: self.catalog.as_ref(),
            patterns: &patterns,
        };
        let out = publish(ports, &steward(self.trail.clone()), job, &choices)
            .await
            .unwrap_or_else(|r| panic!("publish refused: {r:?}"));
        assert_eq!(
            (out.dataset.as_str(), out.rules.as_str()),
            ("clients", "live")
        );
        assert_eq!(out.fields, 2);
    }

    async fn call(&self, uri: &str) -> (axum::http::StatusCode, Vec<u8>) {
        let app: Router = quality::config_export_api::routes(
            self.catalog.clone() as Arc<dyn ReleaseCatalog>,
            self.store.clone(),
        )
        .layer(Extension(steward(self.trail.clone())));
        let req = axum::http::Request::get(uri).body(Body::empty()).unwrap();
        let res = app.oneshot(req).await.unwrap();
        let status = res.status();
        let bytes = axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap();
        (status, bytes.to_vec())
    }

    async fn changes(&self) -> Value {
        let (status, body) = self.call("/quality/configuration/changes").await;
        assert!(status.is_success(), "{status}");
        serde_json::from_slice(&body).unwrap()
    }

    /// `main`'s rules file `Id.yaml` of `loans` replaced, as a form save.
    async fn edit_loans(&self, rules: &str) {
        let import = quality_store::catalog_dolt::DatasetImport {
            dataset: "loans",
            description: None,
            mapping: LOANS,
            rules: &[("Id.yaml".to_string(), rules.to_string())],
        };
        self.catalog
            .0
            .import(
                quality::catalog::DATABASE,
                &import,
                "Steward <s@accounts.invalid>",
            )
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn a_published_table_is_on_main_and_a_form_save_changes_it_there() {
    let f = fixture().await;
    f.publish_clients().await;
    let (mapping, rules) = f
        .catalog
        .files_at("main", "clients")
        .await
        .unwrap()
        .unwrap();
    assert!(mapping.contains("client_id"), "{mapping}");
    assert!(!rules.is_empty(), "the global rules at least");
    let cur = quality::map_form::editor::current(f.catalog.as_ref(), "clients")
        .await
        .unwrap();
    let field = cur.mapping.fields.keys().next().unwrap().clone();
    let body = SaveBody {
        expected: cur.commit.clone(),
        changes: vec![ChangeIn::Describe {
            field: field.clone(),
            text: Some("Descripción de prueba".into()),
        }],
    };
    let patterns = Patterns::default();
    let caller = steward(f.trail.clone());
    let out = save(
        (&f.pool, f.catalog.as_ref(), &patterns),
        &caller,
        "clients",
        &body,
    )
    .await
    .unwrap_or_else(|r| panic!("save refused: {r:?}"));
    assert!(out.mapping_changed);
    assert!(out.commit.is_some());
    let (mapping, _) = f
        .catalog
        .files_at("main", "clients")
        .await
        .unwrap()
        .unwrap();
    assert!(mapping.contains("Descripción de prueba"), "{mapping}");
    // A save against the commit read before is stale.
    let again = save(
        (&f.pool, f.catalog.as_ref(), &patterns),
        &caller,
        "clients",
        &body,
    )
    .await;
    assert_eq!(again.unwrap_err().error, "stale");
}

#[tokio::test]
async fn an_edit_is_exported_and_the_next_releases_compare_three_ways() {
    let f = fixture().await;
    // A dataset already on main: releases land as drafts.
    f.publish_clients().await;
    let a = flow::receive(
        f.catalog.as_ref(),
        &f.store,
        "0.1.0",
        &submission("0.1.0", 'a', RULES),
    )
    .await
    .unwrap();
    assert_eq!(a["state"], "pending_approval", "{a}");
    flow::approve(f.catalog.as_ref(), &f.store, "0.1.0", "steward")
        .await
        .unwrap();
    assert_eq!(f.changes().await["datasets"], serde_json::json!([]));

    // Edited here.
    let edited = RULES.replace("severity: major", "severity: minor");
    f.edit_loans(&edited).await;
    let listed = f.changes().await;
    assert_eq!(listed["release"], "0.1.0");
    let loans = &listed["datasets"][0];
    assert_eq!(loans["dataset"], "loans");
    assert_eq!(loans["exported"], false);
    assert_eq!(loans["files"][0]["path"], "catalog/rules/loans/Id.yaml");
    assert_eq!(loans["files"][0]["change"], "changed");

    // Exported: a zip with the file, the patch and the manifest.
    let (status, zip) = f
        .call("/quality/configuration/exports?datasets=loans")
        .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let text = String::from_utf8_lossy(&zip);
    assert!(text.contains("catalog/rules/loans/Id.yaml"));
    assert!(
        text.contains("-    severity: major\n+    severity: minor\n"),
        "{text}"
    );
    assert!(text.contains("export.json"));
    assert!(f
        .trail
        .0
        .lock()
        .unwrap()
        .contains(&"configuration/export/loans".to_string()));
    assert_eq!(f.changes().await["datasets"][0]["exported"], true);
    let (status, _) = f
        .call("/quality/configuration/exports?datasets=clients")
        .await;
    assert_eq!(
        status,
        axum::http::StatusCode::CONFLICT,
        "not from a release"
    );

    // The next release brings the old file: exported, not merged yet; the
    // installation's kept, the approval not held by it.
    let b = flow::receive(
        f.catalog.as_ref(),
        &f.store,
        "0.2.0",
        &submission("0.2.0", 'b', RULES),
    )
    .await
    .unwrap();
    assert_eq!(b["state"], "pending_approval", "{b}");
    assert_eq!(
        b["conflicts"],
        serde_json::json!([{ "dataset": "loans", "file": "Id.yaml", "exported": true }])
    );
    flow::approve(f.catalog.as_ref(), &f.store, "0.2.0", "steward")
        .await
        .unwrap();
    let (_, rules) = f.catalog.files_at("main", "loans").await.unwrap().unwrap();
    assert_eq!(rules[0].1, edited, "the edit stays");
    assert_eq!(f.changes().await["datasets"][0]["dataset"], "loans");

    // A release that brings the edit: nothing left to export.
    let c = flow::receive(
        f.catalog.as_ref(),
        &f.store,
        "0.3.0",
        &submission("0.3.0", 'c', &edited),
    )
    .await
    .unwrap();
    assert_eq!(c["conflicts"], serde_json::json!([]), "{c}");
    flow::approve(f.catalog.as_ref(), &f.store, "0.3.0", "steward")
        .await
        .unwrap();
    assert_eq!(f.changes().await["datasets"], serde_json::json!([]));
}

/// A release declaring `core`'s loads' watch (decision 0115).
fn with_watch(mut s: Submission, sensitivity: u32) -> Submission {
    s.sources = vec![quality::config_release::SourceIn {
        name: "core_db".into(),
        yaml: format!("driver: postgres\nmonitoring:\n  sensitivity: {sensitivity}\n"),
    }];
    s
}

#[tokio::test]
async fn a_sources_watch_travels_in_the_release_and_an_edit_here_stays() {
    use quality::load_watch::SourceDocuments;
    let f = fixture().await;
    // Edited here first: the table is made on main.
    f.catalog
        .write(
            "other_db",
            "monitoring:\n  warmup_runs: 7\n",
            "A <a@example.invalid>",
        )
        .await
        .unwrap();
    f.publish_clients().await;
    let sensitivity = |doc: Option<String>| quality_load_watch_sensitivity(doc.as_deref());
    // A release brings core_db's: the table, made on both sides, merges.
    let a = flow::receive(
        f.catalog.as_ref(),
        &f.store,
        "0.1.0",
        &with_watch(submission("0.1.0", 'a', RULES), 4),
    )
    .await
    .unwrap();
    assert_eq!(a["state"], "pending_approval", "{a}");
    flow::approve(f.catalog.as_ref(), &f.store, "0.1.0", "steward")
        .await
        .unwrap();
    assert_eq!(sensitivity(f.catalog.read("core_db").await.unwrap()), 4.0);
    assert!(f
        .catalog
        .read("other_db")
        .await
        .unwrap()
        .unwrap()
        .contains("warmup_runs: 7"));
    // Edited here, then a release changes it too: the edit stays.
    f.catalog
        .write(
            "core_db",
            "monitoring:\n  sensitivity: 6\n",
            "A <a@example.invalid>",
        )
        .await
        .unwrap();
    let b = flow::receive(
        f.catalog.as_ref(),
        &f.store,
        "0.2.0",
        &with_watch(submission("0.2.0", 'b', RULES), 5),
    )
    .await
    .unwrap();
    assert_eq!(b["state"], "pending_approval", "{b}");
    flow::approve(f.catalog.as_ref(), &f.store, "0.2.0", "steward")
        .await
        .unwrap();
    assert_eq!(sensitivity(f.catalog.read("core_db").await.unwrap()), 6.0);

    // The edit is listed to export, and exported as the release's file
    // with its monitoring written again (the rest kept).
    let listed = f.changes().await;
    assert_eq!(listed["sources"][0]["source"], "core_db", "{listed}");
    assert_eq!(
        listed["sources"][0]["files"][0]["path"],
        "catalog/sources/core_db.yaml"
    );
    assert_eq!(listed["sources"][0]["exported"], false);
    let (status, zip) = f
        .call("/quality/configuration/exports?sources=core_db")
        .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let text = String::from_utf8_lossy(&zip);
    assert!(
        text.contains("driver: postgres\nmonitoring:\n  sensitivity: 6\n"),
        "{text}"
    );
    assert!(text.contains("+  sensitivity: 6"), "{text}");
    assert!(f
        .trail
        .0
        .lock()
        .unwrap()
        .contains(&"configuration/export/source/core_db".to_string()));
    assert_eq!(f.changes().await["sources"][0]["exported"], true);
}

fn quality_load_watch_sensitivity(doc: Option<&str>) -> f64 {
    doc.unwrap_or_default()
        .lines()
        .find_map(|l| l.trim().strip_prefix("sensitivity:"))
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(0.0)
}

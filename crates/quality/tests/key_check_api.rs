//! The map form's key check (decision 0111), on an ephemeral PostgreSQL,
//! driven without a socket with the `Caller` the server would put in each
//! request: a mapped dataset's check is queued on its newest cut's silver
//! (a `test_rule` run carrying `check: key`), a new table's on its source
//! (a `records` run); each needs `quality:ManageDatasets` on the dataset,
//! a new table's also `quality:ViewSources` on the source; a key empty,
//! with a name twice or not there is refused before; the counts are read
//! by their asker only, and are counts: no key, no value. Synthetic names.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::{Extension, Router};
use contracts::{Access, AuditEntry, AuditTrail, Caller, Module, ModuleRegistry, ViewDetail};
use quality::draft_api::{Approval, DraftCatalog, DraftFiles, DraftInfo, FileEdit, FileSaved};
use quality::module::QualityModule;
use quality::source_store::Sealer;
use quality_store::module_migrations::PgModuleMigrator;
use serde_json::{json, Value};
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;
use uuid::Uuid;

const MAPPING: &str = "dataset: loans\nsource: loans\nkey: [Id]\nfields:\n  \
    Id: { column: id, type: text }\n  Doc: { column: doc, type: text, semantic: document }\n";
const OFFICERS: &str = "dataset: officers\nsource: officers\nkey: [Code]\n\
    owners: { code_fields: [Tipo] }\nfields:\n  Code: { column: code, type: text }\n";
const ANA: &str = "00000000-0000-0000-0000-0000000000a1";
const BEN: &str = "00000000-0000-0000-0000-0000000000b2";
const MAP: &str = "00000000-0000-0000-0000-0000000000c3";

struct NoSealer;
impl Sealer for NoSealer {
    fn seal(&self, _: &str) -> Result<String, String> {
        Err("unused".into())
    }
    fn open(&self, _: &str) -> Result<String, String> {
        Err("unused".into())
    }
}

/// `main` has `loans` and `cards`; nothing written here.
/// Where a published map would land: never reached in these tests.
struct NoMain;
#[async_trait::async_trait]
impl quality::job_map::Drafts for NoMain {
    async fn publish(
        &self,
        _: &str,
        _: &str,
        _: &[(String, String)],
    ) -> Result<Option<String>, String> {
        Err("unused".into())
    }
}

struct Main;
#[async_trait::async_trait]
impl DraftCatalog for Main {
    async fn list(&self, _: &str) -> Result<Vec<DraftInfo>, String> {
        Ok(Vec::new())
    }
    async fn read(&self, _: &str, dataset: &str) -> Result<Option<DraftFiles>, String> {
        Ok(matches!(dataset, "loans" | "cards").then(|| DraftFiles {
            commit: "c1".into(),
            mapping: MAPPING.replace("loans", dataset),
            rules: Vec::new(),
        }))
    }
    /// `loans`, `cards` and the owners' directory `officers`, which
    /// registers `Tipo` as an owner code's field.
    async fn mappings(&self) -> Result<Option<Vec<quality::catalog::DatasetMapping>>, String> {
        let mapping = |dataset: &str, yaml: String| quality::catalog::DatasetMapping {
            dataset: dataset.into(),
            yaml,
        };
        Ok(Some(vec![
            mapping("loans", MAPPING.into()),
            mapping("cards", MAPPING.replace("loans", "cards")),
            mapping("officers", OFFICERS.into()),
        ]))
    }
    async fn approve(&self, _: &str, _: &str, _: &str) -> Result<Approval, String> {
        unreachable!("nothing here writes")
    }
    async fn discard(&self, _: &str) -> Result<bool, String> {
        unreachable!("nothing here writes")
    }
    async fn save_file(&self, _: &FileEdit<'_>, _: bool) -> Result<FileSaved, String> {
        unreachable!("nothing here writes")
    }
}

/// What a person holds: `quality:ManageDatasets` on every dataset or
/// none, and `quality:ViewSources` on `source/core` or none.
#[derive(Clone, Copy)]
struct Steward {
    manage: bool,
    sources: bool,
}
const BOTH: Steward = Steward {
    manage: true,
    sources: true,
};
impl Access for Steward {
    fn can(&self, action: &str, resource: &str) -> bool {
        match action {
            "quality:ManageDatasets" => self.manage && resource.starts_with("dataset/"),
            "quality:ViewSources" => self.sources && resource == "source/core",
            _ => false,
        }
    }
    fn can_some(&self, action: &str) -> bool {
        self.can(action, "dataset/loans") || self.can(action, "source/core")
    }
}

struct Quiet;
#[async_trait::async_trait]
impl AuditTrail for Quiet {
    async fn record(&self, _: &Caller, _: &AuditEntry) -> Result<(), String> {
        Ok(())
    }
    async fn record_view(&self, _: &Caller, _: &AuditEntry, _: &ViewDetail) -> Result<(), String> {
        Ok(())
    }
}

struct Fixture {
    db: testkit::TestDb,
    router: Router,
}

fn profile() -> Value {
    let column = |name: &str, ty: &str| {
        json!({ "name": name, "declared_type": ty, "nullable": true, "primary_key": false,
            "empty": 0, "distinct": 100, "min_length": 1, "max_length": 12,
            "looks": { "email": 0, "mobile": 0, "document": 0, "date": 0, "number": 0, "flag": 0 } })
    };
    json!({ "source": "core", "table": "dbo.clients", "row_estimate": 100, "sampled": 100,
        "columns": [column("ID", "integer"), column("Tipo", "varchar")] })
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
    let options = testkit::app_role(&db).await;
    let columns = json!([
        { "name": "ID", "data_type": "integer" }, { "name": "Tipo", "data_type": "varchar" }
    ]);
    let tables = json!([{ "schema": "dbo", "name": "clients", "columns": columns }]);
    for sql in [
        "GRANT USAGE ON SCHEMA quality TO app",
        "GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA quality TO app",
        "ALTER TABLE quality.jobs OWNER TO app",
        "INSERT INTO quality.sources (name, driver, fields, secrets)
         VALUES ('core', 'sqlserver', '{}', '{}')",
        "INSERT INTO quality.jobs (id, kind, parameters, state)
         VALUES ('00000000-0000-0000-0000-0000000000f1', 'tables', '{\"source\": \"core\"}', 'done')",
        // `loans` has a cut extracted and derived (its derive run done).
        "INSERT INTO quality.cuts (dataset, cut, state, due_at)
         VALUES ('loans', '2026-12-19', 'done', now())",
        "INSERT INTO quality.job_bundles (run, kind, dataset, cut, digest, bundle, asked_by)
         VALUES ('r-derive', 'derive', 'loans', '2026-12-19', 'd', 'b', 'quality')",
        "INSERT INTO quality.job_reports (run, state, report, reported_by)
         VALUES ('r-derive', 'done', '{}', 'runner')",
        // `cards` has a cut extracting, not derived yet: no silver.
        "INSERT INTO quality.cuts (dataset, cut, state, due_at)
         VALUES ('cards', '2026-12-19', 'extracting', now())",
        "INSERT INTO quality.jobs (id, kind, dataset, parameters, state)
         VALUES ('00000000-0000-0000-0000-0000000000c3', 'map', 'clients',
                 '{\"source\": \"core\", \"table\": \"dbo.clients\"}', 'done')",
    ] {
        sqlx::query(sql).execute(&db.pool).await.unwrap();
    }
    sqlx::query(
        "INSERT INTO quality.source_tables (source, job, asked_at, tables)
         VALUES ('core', '00000000-0000-0000-0000-0000000000f1', now(), $1)",
    )
    .bind(tables)
    .execute(&db.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO quality.map_samples (job, dataset, profile) VALUES ($1::uuid, 'clients', $2)",
    )
    .bind(MAP)
    .bind(profile())
    .execute(&db.pool)
    .await
    .unwrap();
    let app = PgPoolOptions::new()
        .max_connections(4)
        .connect_with(options)
        .await
        .unwrap();
    let router = QualityModule::default()
        .with_sources(app, Arc::new(NoSealer), None)
        .with_drafts(Arc::new(Main))
        .with_map_drafts(Arc::new(NoMain))
        .user_router();
    Fixture { db, router }
}

impl Fixture {
    async fn call(
        &self,
        who: &str,
        steward: Steward,
        (method, uri): (&str, &str),
        body: Value,
    ) -> (StatusCode, Value) {
        let caller = Caller::new(
            who.into(),
            None,
            "192.0.2.1".into(),
            None,
            Arc::new(steward),
            Arc::new(Quiet),
        );
        let req = Request::builder()
            .method(method)
            .uri(uri)
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let res = self
            .router
            .clone()
            .layer(Extension(caller))
            .oneshot(req)
            .await
            .unwrap();
        let status = res.status();
        let bytes = axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    async fn job(&self, id: &str) -> (String, Option<String>, Value) {
        sqlx::query_as("SELECT kind, dataset, parameters FROM quality.jobs WHERE id = $1")
            .bind(Uuid::parse_str(id).unwrap())
            .fetch_one(&self.db.pool)
            .await
            .unwrap()
    }
}

const DATASET: (&str, &str) = ("POST", "/quality/datasets/loans/key-check");
const NEW: (&str, &str) = (
    "POST",
    "/quality/maps/00000000-0000-0000-0000-0000000000c3/key-check",
);

#[tokio::test]
async fn a_mapped_datasets_check_reads_its_newest_cut_behind_manage() {
    let f = fixture().await;
    let key = json!({ "key": ["Doc", "Id"] });
    let none = Steward {
        manage: false,
        sources: true,
    };
    let (status, _) = f.call(ANA, none, DATASET, key.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, out) = f.call(ANA, BOTH, DATASET, key.clone()).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{out}");
    assert_eq!(
        (out["read"].as_str(), out["cut"].as_str()),
        (Some("silver"), Some("2026-12-19"))
    );
    let (kind, dataset, p) = f.job(out["job"].as_str().unwrap()).await;
    assert_eq!(
        (kind.as_str(), dataset.as_deref()),
        ("test_rule", Some("loans"))
    );
    assert_eq!(p["check"], "key");
    assert_eq!(p["key"], json!(["Doc", "Id"]));
    assert_eq!(
        (p["cut"].as_str(), p["by"].as_str()),
        (Some("2026-12-19"), Some(ANA))
    );

    for (body, status, why) in [
        (
            json!({ "key": [] }),
            StatusCode::UNPROCESSABLE_ENTITY,
            "key_empty",
        ),
        (
            json!({ "key": ["Id", "Id"] }),
            StatusCode::UNPROCESSABLE_ENTITY,
            "key_repeated",
        ),
        (
            json!({ "key": ["Nope"] }),
            StatusCode::UNPROCESSABLE_ENTITY,
            "unknown_name",
        ),
    ] {
        let (got, out) = f.call(ANA, BOTH, DATASET, body).await;
        assert_eq!((got, out["error"].as_str()), (status, Some(why)));
    }
    let cards = ("POST", "/quality/datasets/cards/key-check");
    let (got, out) = f.call(ANA, BOTH, cards, key).await;
    assert_eq!(
        (got, out["error"].as_str()),
        (StatusCode::CONFLICT, Some("no_cut"))
    );
}

#[tokio::test]
async fn a_new_tables_check_reads_its_source_behind_both_permissions() {
    let f = fixture().await;
    let key = json!({ "key": ["ID"] });
    for steward in [
        Steward {
            manage: false,
            sources: true,
        },
        Steward {
            manage: true,
            sources: false,
        },
    ] {
        let (status, _) = f.call(ANA, steward, NEW, key.clone()).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
    let (status, out) = f.call(ANA, BOTH, NEW, key).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{out}");
    assert_eq!(out["read"], "source");
    let (kind, dataset, p) = f.job(out["job"].as_str().unwrap()).await;
    assert_eq!((kind.as_str(), dataset), ("records", None));
    assert_eq!(
        (p["check"].as_str(), p["source"].as_str()),
        (Some("key"), Some("core"))
    );
    assert_eq!(p["map"], MAP);
    assert_eq!(p["parts"][0]["column"], "ID");
    let (got, out) = f.call(ANA, BOTH, NEW, json!({ "key": ["ID", "ID"] })).await;
    assert_eq!(
        (got, out["error"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("key_repeated"))
    );
}

#[tokio::test]
async fn the_counts_are_their_askers_and_only_counts() {
    let f = fixture().await;
    let (_, out) = f.call(ANA, BOTH, DATASET, json!({ "key": ["Id"] })).await;
    let job = out["job"].as_str().unwrap().to_string();
    let uri = format!("/quality/key-checks/{job}");
    let (status, out) = f.call(ANA, BOTH, ("GET", &uri), Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        (out["state"].as_str(), &out["counts"]),
        (Some("queued"), &Value::Null)
    );

    sqlx::query("UPDATE quality.jobs SET state = 'done' WHERE id = $1::uuid")
        .bind(&job)
        .execute(&f.db.pool)
        .await
        .unwrap();
    let (_, out) = f.call(ANA, BOTH, ("GET", &uri), Value::Null).await;
    assert_eq!(out["state"], "running", "done, its counts not taken yet");
    sqlx::query(
        "INSERT INTO quality.key_checks (job, records, keyless, repeated_keys, repeated_records)
         VALUES ($1::uuid, 1000, 3, 7, 15)",
    )
    .bind(&job)
    .execute(&f.db.pool)
    .await
    .unwrap();
    let (status, out) = f.call(ANA, BOTH, ("GET", &uri), Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(out["state"], "done");
    assert_eq!(
        out["counts"],
        json!({ "records": 1000, "keyless": 3, "repeated_keys": 7, "repeated_records": 15 })
    );
    let mut keys: Vec<&str> = out
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(keys, ["counts", "cut", "error", "key", "read", "state"]);

    let (status, _) = f.call(BEN, BOTH, ("GET", &uri), Value::Null).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "another person's check");
}

/// A chosen key is published only once its check ended (the user's ruling
/// of 2026-12-28), whoever calls: never asked, then under way, refused;
/// counted, it passes the key's step. No key: nothing to wait for.
#[tokio::test]
async fn a_key_is_published_only_once_checked() {
    let f = fixture().await;
    let publish = (
        "POST",
        "/quality/maps/00000000-0000-0000-0000-0000000000c3/publish",
    );
    let with_key =
        |key: Value| json!({ "key": key, "columns": [{ "column": "ID" }, { "column": "Tipo" }] });
    let (status, out) = f.call(ANA, BOTH, publish, with_key(json!(["ID"]))).await;
    assert_eq!(
        (status, out["error"].as_str(), &out["detail"]),
        (
            StatusCode::CONFLICT,
            Some("key_not_checked"),
            &json!(["ID"])
        )
    );
    let (_, asked) = f.call(ANA, BOTH, NEW, json!({ "key": ["ID"] })).await;
    let job = asked["job"].as_str().unwrap().to_string();
    let (status, out) = f.call(ANA, BOTH, publish, with_key(json!(["ID"]))).await;
    assert_eq!(
        (status, out["error"].as_str()),
        (StatusCode::CONFLICT, Some("key_check_running"))
    );
    // Another key's check is not this one's.
    let (_, out) = f
        .call(ANA, BOTH, publish, with_key(json!(["ID", "Tipo"])))
        .await;
    assert_eq!(out["error"], "key_not_checked");
    sqlx::query("UPDATE quality.jobs SET state = 'done', finished_at = now() WHERE id = $1::uuid")
        .bind(&job)
        .execute(&f.db.pool)
        .await
        .unwrap();
    let (_, out) = f.call(ANA, BOTH, publish, with_key(json!(["ID"]))).await;
    assert_eq!(out["error"], "key_check_running", "its counts on their way");
    sqlx::query(
        "INSERT INTO quality.key_checks (job, records, keyless, repeated_keys, repeated_records)
         VALUES ($1::uuid, 100, 0, 0, 0)",
    )
    .bind(&job)
    .execute(&f.db.pool)
    .await
    .unwrap();
    for key in [json!(["ID"]), json!([])] {
        let (status, out) = f.call(ANA, BOTH, publish, with_key(key)).await;
        let error = out["error"].as_str().unwrap_or_default();
        assert!(!error.starts_with("key_"), "{status} {out}");
    }
}

/// The owners' link is published only on a field the owners' directory
/// registers as an owner code's field (`owners.code_fields`): another is
/// refused, naming it and the registered ones.
#[tokio::test]
async fn an_owners_link_needs_a_registered_code_field() {
    let f = fixture().await;
    let publish = (
        "POST",
        "/quality/maps/00000000-0000-0000-0000-0000000000c3/publish",
    );
    let linking = |field: &str| {
        json!({ "key": [], "owners_field": field,
                "columns": [{ "column": "ID" }, { "column": "Tipo" }] })
    };
    let (status, out) = f.call(ANA, BOTH, publish, linking("ID")).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{out}");
    assert_eq!(out["error"], "owners_field_not_registered");
    assert_eq!(out["field"], "ID");
    assert_eq!(out["registered"], json!(["Tipo"]));
    assert_eq!(out["detail"], json!(["ID"]));
    // A registered one passes that step (whatever comes after).
    let (_, out) = f.call(ANA, BOTH, publish, linking("Tipo")).await;
    assert_ne!(out["error"], "owners_field_not_registered", "{out}");
}

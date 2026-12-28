//! The job grants route (decision 0090, point 7.2): with the rules merge's
//! machine token, the job users' grants filled from the catalog's `main`
//! (each dataset's source and its rules' references); without one, 401; a
//! failing catalog, 503. Driven without a socket. Synthetic names only.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use contracts::{Grantee, Grantees};
use quality::catalog::{Catalog, CatalogSnapshot, DatasetMapping, RulesSource};
use quality::job_grants_api::{routes, routes_with_people};
use quality::machine_tokens::{MachineCaller, MachineTokens};
use serde_json::Value;
use tower::ServiceExt;

const URI: &str = "/internal/quality/v1/job-grants";

struct Tokens;
impl MachineTokens for Tokens {
    fn client(&self, token: &str) -> Option<MachineCaller> {
        (token == "rules-merge").then(|| MachineCaller {
            client: "engine-trino".into(),
            machine: None,
        })
    }
}

/// `clients` reads source `core` and references `owners`; `owners`
/// has no source; `broken`'s mapping does not parse.
struct Main {
    fails: bool,
}

#[async_trait::async_trait]
impl Catalog for Main {
    async fn snapshot(&self, dataset: &str) -> Result<Option<CatalogSnapshot>, String> {
        let rules = match dataset {
            "clients" => vec![RulesSource {
                file: "clients.yaml".into(),
                yaml: "dataset: clients\nreferences:\n  owners: { dataset: owners, key: Code }\n\
                       rules:\n  - id: R-01\n    field: Kind\n    check: required\n    severity: major\n"
                    .into(),
            }],
            _ => Vec::new(),
        };
        Ok(Some(CatalogSnapshot {
            commit: "c1".into(),
            mapping: String::new(),
            rules,
            others: Vec::new(),
        }))
    }

    async fn mappings(&self) -> Result<Vec<DatasetMapping>, String> {
        if self.fails {
            return Err("down".into());
        }
        let m = |dataset: &str, yaml: &str| DatasetMapping {
            dataset: dataset.into(),
            yaml: yaml.into(),
        };
        Ok(vec![
            m(
                "clients",
                "dataset: clients\nsource: clients\nfrom: { source: core, table: public.clients }\n\
                 fields:\n  Kind: { column: kind, type: text }\n",
            ),
            m(
                "owners",
                "dataset: owners\nsource: owners\nfields:\n  Code: { column: code, type: text }\n",
            ),
            m("broken", "dataset: [\n"),
        ])
    }
}

async fn ask(fails: bool, token: Option<&str>) -> (StatusCode, Value) {
    let router = routes(Arc::new(Main { fails }), Arc::new(Tokens));
    let mut req = Request::get(URI);
    if let Some(t) = token {
        req = req.header("authorization", format!("Bearer {t}"));
    }
    let res = router
        .oneshot(req.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = res.status();
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn subjects(body: &Value) -> Vec<String> {
    let mut s: Vec<String> = body["grants"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| {
            format!(
                "{} {}",
                g["subject"].as_str().unwrap(),
                g["namespace"].as_str().unwrap()
            )
        })
        .collect();
    s.dedup();
    s
}

#[tokio::test]
async fn the_rules_merge_gets_the_grants_filled_from_main() {
    let (status, body) = ask(false, Some("rules-merge")).await;
    assert_eq!(status, StatusCode::OK);
    let s = subjects(&body);
    for want in [
        "job_rules_clients lake_qd_lake.owners_silver",
        "job_extract_clients src_core.*",
        "job_source_core src_core.*",
        "job_rules_owners lake_qd_lake.owners_silver",
        "job_maint_gold lake_maint_qd_lake.quality_gold",
    ] {
        assert!(s.iter().any(|x| x == want), "{want} not in {s:?}");
    }
    assert!(s.iter().all(|x| !x.contains("broken")), "{s:?}");
    assert!(s.iter().all(|x| !x.starts_with("job_extract_owners src_")));
}

#[tokio::test]
async fn no_token_or_a_failing_catalog_gets_no_grants() {
    assert_eq!(ask(false, None).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(ask(false, Some("other")).await.0, StatusCode::UNAUTHORIZED);
    let (status, body) = ask(true, Some("rules-merge")).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["error"], "catalog_unavailable");
}

/// One person may view `clients` and see its personal data; with `fails`,
/// the IAM does not answer.
struct People {
    fails: bool,
}

#[async_trait::async_trait]
impl Grantees for People {
    async fn allowed(&self, _: &str, resources: &[String]) -> Result<Vec<Grantee>, String> {
        if self.fails {
            return Err("down".into());
        }
        let clients = resources.iter().filter(|r| *r == "pipeline/clients");
        Ok(vec![Grantee {
            account: "acct-1".into(),
            resources: clients.cloned().collect(),
        }])
    }
}

async fn ask_with_people(fails: bool) -> (StatusCode, Value) {
    let router = routes_with_people(
        Arc::new(Main { fails: false }),
        Arc::new(Tokens),
        Arc::new(People { fails }),
    );
    let req = Request::get(URI).header("authorization", "Bearer rules-merge");
    let res = router
        .oneshot(req.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = res.status();
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn the_people_s_grants_come_beside_the_job_users() {
    let (status, body) = ask_with_people(false).await;
    assert_eq!(status, StatusCode::OK);
    let person: Vec<&Value> = body["grants"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|g| g["subject"] == "person-acct-1")
        .collect();
    assert_eq!(
        person,
        [
            // No client dataset with an owner here: no owner's record.
            &serde_json::json!({ "subject": "person-acct-1", "namespace": "gold_qd_lake.quality_gold",
            "tables": quality::owner_grants::RECORDS_GOLD, "privileges": ["SELECT"],
            "rows": { "column": "dataset", "in": [] } }),
            &serde_json::json!({ "subject": "person-acct-1", "namespace": "gold_qd_lake.quality_gold",
            "tables": quality::people_grants::PEOPLE_GOLD.iter()
                .filter(|t| !quality::job_grants::GOLD_WITHOUT_DATASET.contains(t))
                .collect::<Vec<_>>(), "privileges": ["SELECT"],
            "rows": { "column": "dataset", "in": ["clients"] } }),
            // The groups' view has no `dataset`: unfiltered (SECURITY
            // INVOKER, its rows those of the filtered tables under it).
            &serde_json::json!({ "subject": "person-acct-1", "namespace": "gold_qd_lake.quality_gold",
            "tables": quality::job_grants::GOLD_WITHOUT_DATASET, "privileges": ["SELECT"] }),
            // Decision 0089's amendment: its silver, as they also see its
            // personal data (this IAM allows every action alike).
            &serde_json::json!({ "subject": "person-acct-1", "namespace": "gold_qd_lake.clients_silver",
            "tables": ["*"], "privileges": ["SELECT"] })
        ]
    );
    assert!(subjects(&body)
        .iter()
        .any(|s| s == "job_maint_gold lake_maint_qd_lake.quality_gold"));
    let (status, body) = ask_with_people(true).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["error"], "iam_unavailable");
}

/// A migrated database whose `app` role owns what the grants' reads touch.
async fn console_db() -> (testkit::TestDb, sqlx::PgPool) {
    use contracts::ModuleRegistry;
    use quality::module::QualityModule;
    use quality_store::module_migrations::PgModuleMigrator;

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
        "ALTER TABLE quality.source_catalogs OWNER TO app",
        "ALTER TABLE quality.sources OWNER TO app",
        "ALTER TABLE quality.source_engines OWNER TO app",
        "ALTER TABLE quality.source_deletions OWNER TO app",
        "ALTER TABLE quality.dataset_deletions OWNER TO app",
        "ALTER TABLE quality.job_bundles OWNER TO app",
        "ALTER TABLE quality.job_reports OWNER TO app",
        "ALTER TABLE quality.dataset_buckets OWNER TO app",
    ] {
        sqlx::query(sql).execute(&db.pool).await.unwrap();
    }
    let app = sqlx::postgres::PgPoolOptions::new()
        .max_connections(2)
        .connect_with(options)
        .await
        .unwrap();
    (db, app)
}

/// Ruling 84: an open console run's user reads its asker's datasets only;
/// of one whose personal data its asker may not see (a run asked before
/// that was recorded counts so), every source column masked (the ruling of
/// 2026-12-20).
#[tokio::test]
async fn an_open_console_run_gets_its_askers_datasets() {
    use quality::job_grants_api::routes_with_consoles;

    let (_db, app) = console_db().await;
    for (id, state) in [
        ("0b9c6a1e-0000-4000-8000-000000000091", "queued"),
        ("0b9c6a1e-0000-4000-8000-000000000092", "done"),
    ] {
        sqlx::query(
            "INSERT INTO quality.jobs (id, kind, state, parameters)
             VALUES ($1::uuid, 'query', $2, '{\"sql\": \"SELECT 1\", \"datasets\": [\"clients\"]}')",
        )
        .bind(id)
        .bind(state)
        .execute(&app)
        .await
        .unwrap();
    }
    sqlx::query(
        "INSERT INTO quality.jobs (id, kind, state, parameters)
         VALUES ('0b9c6a1e-0000-4000-8000-000000000093'::uuid, 'query', 'running',
                 '{\"sql\": \"SELECT 1\", \"datasets\": [\"clients\"], \"personal\": [\"clients\"]}')",
    )
    .execute(&app)
    .await
    .unwrap();
    let router = routes_with_consoles(Arc::new(Main { fails: false }), Arc::new(Tokens), None, app);
    let req = Request::get(URI).header("authorization", "Bearer rules-merge");
    let res = router
        .oneshot(req.body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    let out: Value = serde_json::from_slice(&bytes).unwrap();
    let all: Vec<&Value> = out["grants"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|g| g["subject"].as_str().unwrap().starts_with("job_console_"))
        .collect();
    let (seeing, console): (Vec<&Value>, Vec<&Value>) = all
        .into_iter()
        .partition(|g| g["subject"] == "job_console_r0b9c6a1e000040008000000000000093");
    // The asker who sees its personal data: nothing masked.
    // Its datasets on qd-lake's lake catalog, and gold's views on every
    // bucket's gold too (none but qd-lake here).
    assert_eq!(seeing.len(), 6);
    assert!(seeing.iter().all(|g| g.get("masked").is_none()));
    assert!(console
        .iter()
        .all(|g| g["subject"] == "job_console_r0b9c6a1e000040008000000000000091"));
    let namespaces: Vec<&str> = console
        .iter()
        .map(|g| g["namespace"].as_str().unwrap())
        .collect();
    assert_eq!(
        namespaces,
        [
            "lake_qd_lake.clients_bronze",
            "lake_qd_lake.clients_silver",
            "lake_qd_lake.quality_gold",
            "gold_qd_lake.quality_gold",
            "lake_qd_lake.quality_gold",
            "gold_qd_lake.quality_gold"
        ]
    );
    // No extract or derive has read the columns back: the mapping's.
    assert_eq!(
        console[0]["masked"],
        serde_json::json!([{"column": "kind"}])
    );
    assert_eq!(
        console[1]["masked"],
        serde_json::json!([
            {"column": "Kind", "type": "varchar"},
            {"column": "_entity_key", "type": "varchar"}
        ])
    );
    assert!(console[2].get("masked").is_none());
    assert_eq!(console[2]["rows"]["in"], serde_json::json!(["clients"]));
    // The same filter on gold's copy (the views read in any bucket's gold).
    assert_eq!(console[3]["rows"], console[2]["rows"]);
    // Gold's views with no `dataset` column: unfiltered, apart.
    for g in [console[4], console[5]] {
        assert_eq!(
            g["tables"],
            serde_json::json!(quality::job_grants::GOLD_WITHOUT_DATASET)
        );
        assert!(g.get("rows").is_none());
    }
}

/// A source no dataset reads yet (one just written, a files source before
/// its first part is mapped) is listed by its own user on its own catalog;
/// one a dataset reads gets that grant once, from the dataset; a database
/// opened in the explorer, its own.
#[tokio::test]
async fn a_source_no_dataset_reads_yet_is_listed_by_its_own_user() {
    use quality::job_grants_api::routes_with_consoles;

    let (_db, app) = console_db().await;
    for sql in [
        "INSERT INTO quality.sources (name, driver, secrets) VALUES ('core', 'postgres', ''),
             ('entregas', 'files', '')",
        "INSERT INTO quality.source_catalogs (key, source, database)
             VALUES ('core__otra', 'core', 'otra')",
    ] {
        sqlx::query(sql).execute(&app).await.unwrap();
    }
    let router = routes_with_consoles(Arc::new(Main { fails: false }), Arc::new(Tokens), None, app);
    let req = Request::get(URI).header("authorization", "Bearer rules-merge");
    let res = router
        .oneshot(req.body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    let out: Value = serde_json::from_slice(&bytes).unwrap();
    let mut sources: Vec<String> = out["grants"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|g| g["subject"].as_str().unwrap().starts_with("job_source_"))
        .map(|g| {
            format!(
                "{} {}",
                g["subject"].as_str().unwrap(),
                g["namespace"].as_str().unwrap()
            )
        })
        .collect();
    sources.sort();
    assert_eq!(
        sources,
        [
            "job_source_core src_core.*",
            "job_source_core__otra src_core__otra.*",
            "job_source_entregas src_entregas.*",
        ]
    );
}

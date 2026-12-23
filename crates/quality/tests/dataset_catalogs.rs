//! The dataset catalogs route (decision 0114, layers per bucket; ruling of
//! 2026-12-23), on an ephemeral PostgreSQL: each dataset with layers or a
//! layers bucket, its gold catalog and its schemas, for a results reader's
//! machine token only. The shape is the contract bi-superset reads
//! (`config/qd_catalogs.py`). Needs Docker. Synthetic names only.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use contracts::ModuleRegistry;
use quality::dataset_catalogs::{routes, PATH};
use quality::machine_tokens::{MachineCaller, MachineTokens};
use quality::module::QualityModule;
use quality::results_callers::{Readers, ReadersOnly};
use quality_store::module_migrations::PgModuleMigrator;
use serde_json::{json, Value};
use tower::ServiceExt;

struct Tokens;
impl MachineTokens for Tokens {
    fn client(&self, token: &str) -> Option<MachineCaller> {
        Some(MachineCaller {
            client: token.to_owned(),
            machine: None,
        })
    }
}

async fn get(app: &axum::Router, token: Option<&str>) -> (StatusCode, Value) {
    let mut req = Request::get(PATH);
    if let Some(t) = token {
        req = req.header("authorization", format!("Bearer {t}"));
    }
    let res = app
        .clone()
        .oneshot(req.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = res.status();
    let body = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
}

#[tokio::test]
async fn a_readers_client_gets_each_datasets_catalog() {
    let db = testkit::spawn_test_db().await;
    let mut migrator = PgModuleMigrator::load(&db.pool).await.unwrap();
    ModuleRegistry::new()
        .register(QualityModule::default())
        .run_migrations(&mut migrator)
        .unwrap();
    migrator.run(&db.pool).await.unwrap();
    for (dataset, state, step) in [
        ("clientes", "done", None),
        ("detallado", "failed", Some("extract")),
        ("fallido", "failed", Some("prepare")),
        ("nuevo", "extracting", None),
    ] {
        sqlx::query(
            "INSERT INTO quality.cuts (dataset, cut, state, failed_step, due_at) \
             VALUES ($1, DATE '2026-12-22', $2, $3, now())",
        )
        .bind(dataset)
        .bind(state)
        .bind(step)
        .execute(&db.pool)
        .await
        .unwrap();
    }
    for (dataset, bucket) in [("clientes", "datos-b"), ("asesores", "datos-a")] {
        sqlx::query("INSERT INTO quality.dataset_buckets (dataset, bucket) VALUES ($1, $2)")
            .bind(dataset)
            .bind(bucket)
            .execute(&db.pool)
            .await
            .unwrap();
    }
    let readers = Readers::default();
    let app = routes(
        db.pool.clone(),
        Arc::new(ReadersOnly {
            tokens: Arc::new(Tokens),
            readers: readers.clone(),
        }),
    );
    assert_eq!(get(&app, None).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(
        get(&app, Some("bi-superset-machine")).await.0,
        StatusCode::UNAUTHORIZED,
        "no reader known yet"
    );
    readers.update(vec!["bi-superset-machine".into()]);
    assert_eq!(
        get(&app, Some("engine-trino-machine")).await.0,
        StatusCode::UNAUTHORIZED
    );
    let (status, body) = get(&app, Some("bi-superset-machine")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({ "default": "gold_qd_lake", "datasets": [
            { "dataset": "asesores", "bucket": "datos-a", "catalog": "gold_datos_a",
              "schemas": ["asesores_bronze", "asesores_silver"] },
            { "dataset": "clientes", "bucket": "datos-b", "catalog": "gold_datos_b",
              "schemas": ["clientes_bronze", "clientes_silver"] },
            { "dataset": "detallado", "bucket": "qd-lake", "catalog": "gold_qd_lake",
              "schemas": ["detallado_bronze", "detallado_silver"] },
        ] })
    );
}

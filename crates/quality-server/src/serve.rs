//! `quality-server serve`: the module's database migrated, its scheduler
//! and metrics started, and its routes served behind Traefik.
//!
//! Served now: the module's routes that need nothing of the core (`GET
//! /health`; the workers' routes come with their tokens). The people's
//! routes need who calls and what they may do, which the core answers
//! (`/v1/iam/effective`); they are mounted with that client (decision 0107,
//! step 3).

use std::net::SocketAddr;

use axum::routing::get;
use axum::Router;
use quality_store::{PgConfig, PgPool, SecretBox};

use crate::config::Config;
use crate::{database, init_tracing};

type Failure = Box<dyn std::error::Error>;

/// The secret the sources' credentials are sealed with (the manifest's
/// `sealing-key`).
const SEALING_KEY: &str = "QUALITY_SEALING_KEY";

pub(crate) async fn serve() -> Result<(), Failure> {
    init_tracing();
    let config = Config::from_env()?;
    let db = database::connect(&PgConfig::from_env()?).await?;
    let pool = db.pool;

    let report = crate::modules::migrate(&crate::modules::registry(), &pool).await?;
    tracing::info!(
        applied = report.applied.len(),
        already_present = report.skipped.len(),
        "module migrations complete"
    );

    let dolt = crate::catalog_wiring::DoltSnapshots::from_env()?;
    if dolt.is_none() {
        tracing::warn!(
            cause = "catalog_not_configured",
            "no catalog: DOLT_URL is not set, the routes that read it answer 503"
        );
    }
    if let Some(d) = &dolt {
        crate::config_release_wiring::spawn_check(d.clone(), &pool);
    }
    let secret_box = SecretBox::from_secret(SEALING_KEY)?;
    let modules = crate::modules::serving(&pool, secret_box, dolt)?;
    modules.init()?;
    crate::background::spawn_scheduler(pool.clone());

    let app = app(&modules, pool);
    let listener = tokio::net::TcpListener::bind(config.socket_addr()).await?;
    tracing::info!(addr = %listener.local_addr()?, "listening");
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await?;
    Ok(())
}

fn app(modules: &contracts::ModuleRegistry, pool: PgPool) -> Router {
    let metrics = crate::metrics_wiring::start(pool.clone());
    modules
        .router(Router::new().route("/health", get(health)).with_state(pool))
        .layer(axum::middleware::from_fn_with_state(
            metrics,
            http_kit::metrics::track,
        ))
        .layer(axum::middleware::from_fn(
            http_kit::telemetry::request_context,
        ))
}

/// `200` when the database answers, `503` otherwise: the container's
/// healthcheck.
async fn health(
    axum::extract::State(pool): axum::extract::State<PgPool>,
) -> axum::http::StatusCode {
    match sqlx::query("SELECT 1").execute(&pool).await {
        Ok(_) => axum::http::StatusCode::OK,
        Err(_) => axum::http::StatusCode::SERVICE_UNAVAILABLE,
    }
}

//! `quality-server serve`: the module's database migrated, its scheduler
//! and metrics started, and its routes served behind Traefik.
//!
//! What it serves is [`crate::routes`].

use std::net::SocketAddr;

use quality_store::{PgConfig, SecretBox};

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

    let metrics = crate::metrics_wiring::start(pool.clone());
    let app = crate::routes::app(&modules, pool, &crate::routes::web_dir())
        .layer(axum::middleware::from_fn_with_state(
            metrics,
            http_kit::metrics::track,
        ))
        .layer(axum::middleware::from_fn(
            http_kit::telemetry::request_context,
        ));
    let listener = tokio::net::TcpListener::bind(config.socket_addr()).await?;
    tracing::info!(addr = %listener.local_addr()?, "listening");
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await?;
    Ok(())
}

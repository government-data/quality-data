//! `quality-server serve`: the module's database migrated, the catalog,
//! the core and the bundles' key found, its background work started, and
//! its routes served behind Traefik.
//!
//! What it serves is [`crate::routes`].

use std::net::SocketAddr;
use std::sync::Arc;

use axum::Router;
use quality_store::{PgConfig, PgPool, SecretBox};

use crate::catalog_wiring::DoltSnapshots;
use crate::config::Config;
use crate::core::Core;
use crate::people::People;
use crate::runners::BundleKey;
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

    let dolt = catalog()?;
    if let Some(d) = &dolt {
        crate::config_release_wiring::spawn_check(d.clone(), &pool);
    }
    let main = dolt
        .clone()
        .map(|d| d as Arc<dyn quality::catalog::Catalog>);
    let core = core()?;
    let people = core.clone().map(People::new);
    let links = core.as_ref().map(|c| crate::owners::linker(c, &pool));
    let accounts = core.clone().zip(links.clone()).map(|(c, l)| {
        crate::owners::CoreAccounts::new(c, l) as Arc<dyn quality::campaigns::accounts::Accounts>
    });
    let people = people.map(|p| p.with_links(links.clone()));
    let sealer: Arc<dyn quality::source_store::Sealer> = Arc::new(crate::modules::BoxSealer(
        SecretBox::from_secret(SEALING_KEY)?,
    ));
    let locations = core.clone().map(|core| {
        Arc::new(crate::locations_wiring::CoreLocations {
            core,
            pool: pool.clone(),
            sealer,
        }) as Arc<dyn quality::files_location::Locations>
    });
    let events_token =
        quality_store::key_from_env(SEALING_KEY)?.map(|k| crate::file_events_api::token(&k));
    let outside = crate::modules::Outside {
        core: core.clone(),
        bundle_key: BundleKey::from_env()?.map(Arc::new),
        callers: quality::orchestrator_callers::Provider::default(),
        readers: quality::results_callers::Readers::default(),
        links,
        accounts,
        locations,
    };
    let modules = crate::modules::serving(
        &pool,
        SecretBox::from_secret(SEALING_KEY)?,
        dolt.clone(),
        &outside,
    )?;
    modules.init()?;
    background(&pool, &outside, people.clone(), main, events_token.clone());

    let mut app = app(&modules, pool.clone(), &outside, people, dolt);
    if let (Some(_), Some(token)) = (&outside.core, events_token) {
        app = app.merge(crate::file_events_api::routes(pool, token));
    }
    let listener = tokio::net::TcpListener::bind(config.socket_addr()).await?;
    tracing::info!(addr = %listener.local_addr()?, "listening");
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await?;
    Ok(())
}

/// The catalog on Dolt; `None` without `DOLT_URL`.
fn catalog() -> Result<Option<Arc<DoltSnapshots>>, Failure> {
    let dolt = DoltSnapshots::from_env()?;
    if dolt.is_none() {
        tracing::warn!(
            cause = "catalog_not_configured",
            "no catalog: DOLT_URL is not set, the routes that read it answer 503"
        );
    }
    Ok(dolt)
}

/// The core, its keys read in the background; `None` without `CORE_URL`.
fn core() -> Result<Option<Arc<Core>>, Failure> {
    let core = Core::from_env()?;
    match &core {
        Some(c) => c.keys.spawn(),
        None => tracing::warn!(
            cause = "core_not_configured",
            "no core: CORE_URL is not set, the people's and the runners' routes are not served"
        ),
    }
    Ok(core)
}

/// The scheduler, and with the core: who may call the runners' routes, the
/// platform's time zone and machines, and the core's events.
fn background(
    pool: &PgPool,
    outside: &crate::modules::Outside,
    people: Option<People>,
    catalog: Option<Arc<dyn quality::catalog::Catalog>>,
    events_token: Option<String>,
) {
    crate::background::spawn_scheduler(pool.clone(), outside.core.is_some());
    let Some(core) = &outside.core else {
        return;
    };
    crate::runners::spawn_callers(
        core.clone(),
        outside.callers.clone(),
        outside.readers.clone(),
    );
    crate::platform_sync::spawn(core.clone(), pool.clone());
    crate::notices_wiring::spawn(core, pool.clone());
    crate::platform_sync::spawn_lake_pause(core.clone());
    let labels = quality::owner_labels::Labels::new(catalog.clone());
    crate::platform_sync::spawn_labels(core.clone(), labels.clone());
    crate::orchestrator_wiring::spawn(core, pool, catalog.clone());
    let converter = catalog
        .clone()
        .map(|catalog| quality::files_convert_run::Converter {
            pool: pool.clone(),
            catalog,
            lake: Arc::new(crate::lake_files_wiring::LakeObjects::over_core(
                core.clone(),
            )),
            spool: quality::files_api::spool_dir(),
            locations: outside.locations.clone(),
        });
    crate::converter_wiring::spawn(core, converter);
    if let Some(locations) = outside.locations.clone() {
        let lake: Arc<dyn quality::files_api::LakeFiles> = Arc::new(
            crate::lake_files_wiring::LakeObjects::over_core(core.clone()),
        );
        spawn_locations(pool, &locations, lake, catalog.clone(), events_token);
    }
    if let Some(accounts) = &outside.accounts {
        crate::owners::spawn_notifier(core, pool, accounts.clone(), labels);
    }
    crate::events_wiring::spawn(
        core.clone(),
        crate::events_wiring::Handlers {
            pool: pool.clone(),
            people,
            deleted: outside.links.clone().map(|links| {
                Arc::new(move |account: String| {
                    let links = links.clone();
                    tokio::spawn(async move {
                        if let Err(e) = links.forget(&account, None).await {
                            tracing::warn!("owner link of a deleted account: {e}");
                        }
                    });
                }) as Arc<dyn Fn(String) + Send + Sync>
            }),
            changed: outside.links.clone().map(|links| {
                Arc::new(move |account: String| {
                    let links = links.clone();
                    tokio::spawn(async move {
                        if let Err(e) = links.relink(&account).await {
                            tracing::warn!("owner link of a new or changed account: {e}");
                        }
                    });
                }) as Arc<dyn Fn(String) + Send + Sync>
            }),
        },
    );
}

/// Files sources over the lake: their buckets claimed and the lake told
/// which prefixes to report (every minute), and the lake's events of their
/// objects handled as they come (every two seconds), with the cuts they
/// start.
fn spawn_locations(
    pool: &PgPool,
    locations: &Arc<dyn quality::files_location::Locations>,
    lake: Arc<dyn quality::files_api::LakeFiles>,
    catalog: Option<Arc<dyn quality::catalog::Catalog>>,
    token: Option<String>,
) {
    let (p, l) = (pool.clone(), locations.clone());
    tokio::spawn(async move {
        let mut passed = quality::files_reconcile::Passed::new();
        loop {
            // Verdicts another build of the checker took (an image changed):
            // taken again, so a file's verdict follows the running checker.
            if let Err(e) = quality::files_reconcile::recheck_stale(&p, &l, &lake).await {
                tracing::warn!("files' verdicts taken again: {e}");
            }
            if let Err(e) = quality::files_location::claim_all(&p, l.as_ref()).await {
                tracing::warn!("claiming files sources' data buckets: {e}");
            }
            if let Some(token) = &token {
                let at = (crate::file_events_api::PATH, token.as_str());
                if let Err(e) = quality::files_events_subs::subscribe_all(&p, l.as_ref(), at).await
                {
                    tracing::warn!("the lake's file events: {e}");
                }
            }
            if let Err(e) = quality::files_reconcile::list_next(&p, l.as_ref(), &mut passed).await {
                tracing::warn!("a files source's daily listing: {e}");
            }
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
        }
    });
    let worker = quality::files_events::Worker {
        pool: pool.clone(),
        locations: locations.clone(),
        catalog,
    };
    tokio::spawn(async move {
        loop {
            if let Err(e) = quality::files_events::handle_pending(&worker).await {
                tracing::warn!("the lake's file events not handled: {e}");
            }
            if let Err(e) = quality::files_events_subs::open_due(&worker.pool).await {
                tracing::warn!("cuts on a file's arrival: {e}");
            }
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        }
    });
}

/// Every route, with the bundles' keys, the metrics and the request's
/// context; with the core, the job grants, the update agent's
/// configuration releases and its seed's calls.
fn app(
    modules: &contracts::ModuleRegistry,
    pool: PgPool,
    outside: &crate::modules::Outside,
    people: Option<People>,
    dolt: Option<Arc<DoltSnapshots>>,
) -> Router {
    let metrics = crate::metrics_wiring::start(pool.clone());
    let mut app = crate::routes::app(modules, pool.clone(), &crate::routes::web_dir(), people);
    if let Some(key) = &outside.bundle_key {
        app = app.merge(key.routes());
    }
    if let Some(core) = &outside.core {
        let main = dolt
            .clone()
            .map(|d| d as Arc<dyn quality::catalog::Catalog>);
        app = app.merge(crate::grants_wiring::routes(core, main, &pool));
        app = app.merge(quality::dataset_catalogs::routes(
            pool.clone(),
            Arc::new(quality::results_callers::ReadersOnly {
                tokens: Arc::new(crate::runners::RunnerTokens(core.clone())),
                readers: outside.readers.clone(),
            }),
        ));
        if let Some(d) = &dolt {
            app = app.merge(quality::source_dashboard_api::internal_routes(
                quality::source_dashboard_api::Internal {
                    pool: pool.clone(),
                    documents: d.clone(),
                    catalog: d.clone(),
                    tokens: Arc::new(quality::results_callers::ReadersOnly {
                        tokens: Arc::new(crate::runners::RunnerTokens(core.clone())),
                        readers: outside.readers.clone(),
                    }),
                    reports: quality::source_dashboard_api::Reports::global(),
                },
            ));
        }
        app = app.merge(crate::seed_api::routes(modules, pool.clone(), core.clone()));
        if let Some(d) = dolt {
            app = app.merge(crate::configuration_api::routes(
                d,
                quality::config_release::ReleaseStore::new(pool),
                core.clone(),
            ));
        }
    }
    app.layer(axum::middleware::from_fn_with_state(
        metrics,
        http_kit::metrics::track,
    ))
    .layer(axum::middleware::from_fn(crate::language::per_request))
    .layer(axum::middleware::from_fn(
        http_kit::telemetry::request_context,
    ))
}

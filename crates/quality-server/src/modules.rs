//! The quality module as this server mounts it, and its migrations on its
//! own PostgreSQL database (decision 0107): the server is the module's
//! composition root, as the core's `server` was before the split.
//!
//! What the module took from the core in process (the lake, the jobs'
//! Trino tokens, the audit log, the people's accounts and the mail) are
//! calls to the core's API with the module's machine client; the bundles
//! are signed with the module's own key (decision 0107).

use std::sync::Arc;

use contracts::{MigrationReport, ModuleRegistry};
use quality::bundle::BundleSigner;
use quality::bundle_api::BundleServices;
use quality::campaigns::accounts::Accounts;
use quality::job_sources::IssueLog;
use quality::lake::TableCatalog;
use quality::machine_tokens::MachineTokens;
use quality::manifest::ManifestStore;
use quality::module::QualityModule;
use quality::orchestrator_callers::{OrchestratorOnly, Provider};
use quality::owner_links::Linker;
use quality::proposal::Patterns;
use quality::run_report_api::RunReportServices;
use quality::run_source_api::RunSourceServices;
use quality::run_token_api::RunTokenServices;
use quality::source_store::Sealer;
use quality_store::module_migrations::PgModuleMigrator;
use quality_store::{PgPool, SecretBox};

use crate::catalog_wiring::DoltSnapshots;
use crate::core::Core;
use crate::lake_wiring::CoreLake;
use crate::runners::{BundleKey, CoreIssues, CoreTrino, RunnerTokens};

/// The module as its schema: what `migrate` and `init` need.
pub(crate) fn registry() -> ModuleRegistry {
    ModuleRegistry::new().register(QualityModule::default())
}

/// What the module's routes reach besides its database: the core (people,
/// lake, Trino tokens, audit) and the bundles' key. Each is optional: a
/// route that needs one it lacks is not served.
pub(crate) struct Outside {
    pub(crate) core: Option<Arc<Core>>,
    pub(crate) bundle_key: Option<Arc<BundleKey>>,
    pub(crate) callers: Provider,
    /// Who may ask the results' routes (`quality-results`' requirers).
    pub(crate) readers: quality::results_callers::Readers,
    /// The owner links and a campaign's accounts, over the core's.
    pub(crate) links: Option<Arc<Linker>>,
    pub(crate) accounts: Option<Arc<dyn Accounts>>,
    /// Files sources' buckets (decision 0114, amendment of 2026-12-22).
    pub(crate) locations: Option<Arc<dyn quality::files_location::Locations>>,
}

/// The module with the services its routes use: the sources' secrets
/// sealed with the module's key, the catalog on Dolt (`DOLT_URL`) for the
/// drafts, the rules and the configuration releases; with the core, the
/// lake's tables and the cuts' manifests; with the core and the bundles'
/// key, the job runners' routes.
pub(crate) fn serving(
    pool: &PgPool,
    secret_box: SecretBox,
    dolt: Option<Arc<DoltSnapshots>>,
    outside: &Outside,
) -> Result<ModuleRegistry, Box<dyn std::error::Error>> {
    let catalog = dolt
        .clone()
        .map(|d| d as Arc<dyn quality::catalog::Catalog>);
    let sealer: Arc<dyn Sealer> = Arc::new(BoxSealer(secret_box));
    let watch = load_watch(dolt.as_ref(), outside, catalog.clone());
    let lake = outside.core.clone().map(|c| Arc::new(CoreLake(c)));
    if let Some(l) = &lake {
        quality::prepare_check::install(l.clone() as Arc<dyn TableCatalog>);
    }
    let manifests = lake.clone().map(|l| l as Arc<dyn ManifestStore>);
    let quality = match &lake {
        Some(l) => QualityModule::default().with_tables(l.clone() as Arc<dyn TableCatalog>),
        None => QualityModule::default(),
    }
    .with_sources(pool.clone(), sealer.clone(), catalog.clone())
    .with_patterns(semantic_patterns()?)
    .with_load_watch(watch.clone());
    let quality = match &outside.core {
        Some(core) => quality
            .with_lake_files(Arc::new(crate::lake_files_wiring::LakeObjects::over_core(
                core.clone(),
            )))
            .with_account_names(Arc::new(crate::owners::CoreAccountNames::new(core.clone())))
            .with_layers(Arc::new(crate::layers_wiring::CoreLayers(core.clone()))),
        None => quality,
    };
    let quality = with_outside(quality, outside);
    let quality = match &outside.accounts {
        Some(accounts) => quality.with_campaigns(quality::campaigns_api::CampaignServices {
            pool: pool.clone(),
            accounts: accounts.clone(),
            catalog: catalog.clone(),
        }),
        None => quality,
    };
    let quality = match dolt.clone() {
        Some(d) => quality
            .with_drafts(d.clone() as Arc<dyn quality::draft_api::DraftCatalog>)
            .with_map_drafts(d.clone() as Arc<dyn quality::job_map::Drafts>)
            .with_releases(
                d as Arc<dyn quality::config_release::flow::ReleaseCatalog>,
                quality::config_release::ReleaseStore::new(pool.clone()),
            ),
        None => quality,
    };
    let (Some(core), Some(key)) = (&outside.core, &outside.bundle_key) else {
        tracing::warn!(
            cause = "runners_not_configured",
            "no core or no bundle key: the job runners' routes are not served"
        );
        return Ok(ModuleRegistry::new().register(quality));
    };
    let tokens: Arc<dyn MachineTokens> = Arc::new(OrchestratorOnly {
        tokens: Arc::new(RunnerTokens(core.clone())),
        provider: outside.callers.clone(),
    });
    let signer = key.clone() as Arc<dyn BundleSigner>;
    let log: Arc<dyn IssueLog> = Arc::new(CoreIssues(core.clone()));
    let bundles = BundleServices {
        tokens: tokens.clone(),
        signer: signer.clone(),
        compiler: Arc::new(crate::job_compiler::TrinoJobs {
            pool: pool.clone(),
            catalog: catalog.clone(),
            manifests,
        }),
    };
    let run_tokens = RunTokenServices {
        tokens: tokens.clone(),
        issuer: Arc::new(CoreTrino(core.clone())),
        log: log.clone(),
    };
    let reports = RunReportServices {
        tokens: tokens.clone(),
        signer,
        catalog: catalog.clone(),
        sealer: Some(sealer.clone()),
        log: Some(log.clone()),
        links: outside.links.clone(),
        watch: Some(watch),
    };
    let quality = quality
        .with_bundles(pool.clone(), bundles)
        .with_run_tokens(pool.clone(), run_tokens)
        .with_run_reports(pool.clone(), reports);
    let quality = match catalog {
        Some(catalog) => quality.with_run_sources(
            pool.clone(),
            RunSourceServices {
                tokens,
                sealer,
                catalog,
                log,
                layers: Arc::new(crate::layers_wiring::CoreLayers(core.clone())),
            },
        ),
        None => quality,
    };
    Ok(ModuleRegistry::new().register(quality))
}

/// The module with what `outside` reaches: files sources' buckets and the
/// owner links.
fn with_outside(quality: QualityModule, outside: &Outside) -> QualityModule {
    let quality = match &outside.locations {
        Some(l) => quality.with_locations(l.clone()),
        None => quality,
    };
    match &outside.links {
        Some(links) => quality.with_links(links.clone()),
        None => quality,
    }
}

/// The loads' watch (decision 0115): the sources' documents on Dolt, the
/// accounts' names over the core (its bell's notices go with the others',
/// [`quality::notices::reconcile`]).
fn load_watch(
    dolt: Option<&Arc<DoltSnapshots>>,
    outside: &Outside,
    catalog: Option<Arc<dyn quality::catalog::Catalog>>,
) -> Arc<quality::load_watch::Watch> {
    Arc::new(quality::load_watch::Watch {
        documents: dolt
            .cloned()
            .map(|d| d as Arc<dyn quality::load_watch::SourceDocuments>),
        names: outside.core.clone().map(|c| {
            Arc::new(crate::owners::CoreAccountNames::new(c))
                as Arc<dyn quality::files::AccountNames>
        }),
        catalog,
    })
}

/// An installation's own semantic patterns (decision 0090, ruling 41):
/// `QUALITY_SEMANTIC_PATTERNS` (or its `_FILE`): a JSON object with the ones
/// it changes (`email`, `mobile`, `document`, `date`, `number`, `flag`); the
/// rest are Colombia's. Each must be a valid RE2 pattern, or the server
/// does not start.
fn semantic_patterns() -> Result<Patterns, Box<dyn std::error::Error>> {
    patterns_from(quality_store::key_from_env("QUALITY_SEMANTIC_PATTERNS")?)
}

fn patterns_from(json: Option<String>) -> Result<Patterns, Box<dyn std::error::Error>> {
    let Some(json) = json else {
        return Ok(Patterns::default());
    };
    let patterns: Patterns =
        serde_json::from_str(&json).map_err(|e| format!("QUALITY_SEMANTIC_PATTERNS: {e}"))?;
    if let Some(kind) = patterns.refused() {
        return Err(format!("QUALITY_SEMANTIC_PATTERNS: {kind} is not a valid RE2 pattern").into());
    }
    Ok(patterns)
}

/// The sources' secrets sealed with the module's key (its `sealing-key`
/// secret), as the core seals its settings with its own.
pub(crate) struct BoxSealer(pub(crate) SecretBox);

impl Sealer for BoxSealer {
    fn seal(&self, plain: &str) -> Result<String, String> {
        self.0.encrypt(plain)
    }

    fn open(&self, sealed: &str) -> Result<String, String> {
        self.0.decrypt(sealed)
    }
}

/// Applies the module's migrations: refuses to start if one already
/// applied has changed.
pub(crate) async fn migrate(
    modules: &ModuleRegistry,
    pool: &PgPool,
) -> Result<MigrationReport, Box<dyn std::error::Error>> {
    let mut migrator = PgModuleMigrator::load(pool).await?;
    migrator.verify(modules.modules().iter().flat_map(|m| {
        m.migrations()
            .into_iter()
            .map(move |mig| (format!("{}::{}", m.name(), mig.name), mig.sql))
    }))?;
    let report = modules.run_migrations(&mut migrator)?;
    migrator.run(pool).await?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_installations_patterns_must_be_valid_re2() {
        assert_eq!(patterns_from(None).unwrap(), Patterns::default());
        let mobile = patterns_from(Some(r#"{ "mobile": "9\\d{8}" }"#.into())).unwrap();
        assert_eq!(
            (mobile.mobile.as_str(), mobile.email),
            (r"9\d{8}", Patterns::default().email)
        );
        for bad in [
            r#"{ "mobile": "(unclosed" }"#,
            r#"{ "mobile": " " }"#,
            r#"{ "phone": "x" }"#,
            "not json",
        ] {
            assert!(patterns_from(Some(bad.into())).is_err(), "{bad}");
        }
    }
}

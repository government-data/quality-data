//! The quality core as a feature module (`contracts::Module`): its schema
//! and its routes. `server` registers it.

use std::sync::Arc;

use axum::Router;
use contracts::{Drain, Migration, Module};
use sqlx::PgPool;

use crate::bundle_api::{self, BundleServices};
use crate::campaigns_api::{self, CampaignServices};
use crate::catalog::Catalog;
use crate::config_release::flow::ReleaseCatalog;
use crate::config_release::ReleaseStore;
use crate::config_release_api;
use crate::console_api;
use crate::cut_api;
use crate::dataset_api;
use crate::delete_api;
use crate::deploy_api;
use crate::draft_api::{self, DraftCatalog};
use crate::draft_history;
use crate::drain::QualityDrain;
use crate::edit_api;
use crate::entity_lookup_api;
use crate::field_api;
use crate::lake::TableCatalog;
use crate::lake_tables;
use crate::load_api;
use crate::map_api;
use crate::owner_links::Linker;
use crate::owner_links_api;
use crate::proposal::Patterns;
use crate::records_api;
use crate::rule_test;
use crate::rules_api;
use crate::run_report_api::{self, RunReportServices};
use crate::run_source_api::{self, RunSourceServices};
use crate::run_token_api::{self, RunTokenServices};
use crate::schedule_api;
use crate::sla_api;
use crate::source_api;
use crate::source_store::Sealer;
use crate::split_api;
use crate::tables_api;
use crate::unconfigured::Unconfigured;

/// The quality module. [`Default`] carries only its schema (migrations);
/// the `with_*` services its routes too.
#[derive(Default)]
pub struct QualityModule {
    /// The lake's table catalog: deleting a dataset's tables and listing
    /// the lake; without it, neither reaches the lake.
    tables: Option<Arc<dyn TableCatalog>>,
    sources: Option<SourceServices>,
    patterns: Patterns,
    drafts: Option<Arc<dyn DraftCatalog>>,
    /// Where the map form publishes a new dataset on `main` (decision 0111).
    map_drafts: Option<Arc<dyn crate::job_map::Drafts>>,
    bundles: Option<(PgPool, BundleServices)>,
    run_tokens: Option<(PgPool, RunTokenServices)>,
    run_sources: Option<(PgPool, RunSourceServices)>,
    run_reports: Option<(PgPool, RunReportServices)>,
    /// An entity's configuration releases (decision 0096).
    releases: Option<(Arc<dyn ReleaseCatalog>, ReleaseStore)>,
    /// People's owner links (decision 0098).
    links: Option<Arc<Linker>>,
    /// Campaigns (decision 0098, point 8).
    campaigns: Option<CampaignServices>,
    /// The lake's objects files land in (decision 0114).
    lake_files: Option<Arc<dyn crate::files_api::LakeFiles>>,
    account_names: Option<Arc<dyn crate::files::AccountNames>>,
    /// Files sources' buckets (decision 0114, amendment of 2026-12-22).
    locations: Option<Arc<dyn crate::files_location::Locations>>,
    layers: Option<Arc<dyn crate::layers_install::LakeLayers>>,
    /// The loads' watch (decision 0115): its settings' document and bell.
    watch: Arc<crate::load_watch::Watch>,
}

/// What the sources' routes use: the store, its sealer, and the catalog.
struct SourceServices {
    pool: PgPool,
    sealer: Arc<dyn Sealer>,
    catalog: Option<Arc<dyn Catalog>>,
}

impl std::fmt::Debug for QualityModule {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QualityModule")
            .field("tables", &self.tables.is_some())
            .field("source_routes", &self.sources.is_some())
            .finish()
    }
}

impl QualityModule {
    /// With the lake's table catalog.
    #[must_use]
    pub fn with_tables(mut self, tables: Arc<dyn TableCatalog>) -> Self {
        self.tables = Some(tables);
        self
    }

    /// With the routes for people: the sources', their secrets sealed by
    /// `sealer`, _Run now_ and the schedules; without the `catalog`, no
    /// source can be deleted and no dataset run or scheduled.
    #[must_use]
    pub fn with_sources(
        mut self,
        pool: PgPool,
        sealer: Arc<dyn Sealer>,
        catalog: Option<Arc<dyn Catalog>>,
    ) -> Self {
        self.sources = Some(SourceServices {
            pool,
            sealer,
            catalog,
        });
        self
    }

    /// With the installation's semantic patterns, for the maps it queues
    /// (decision 0038); Colombia's by default.
    #[must_use]
    pub fn with_patterns(mut self, patterns: Patterns) -> Self {
        self.patterns = patterns;
        self
    }

    /// Names whoever landed a file or saved a layout by e-mail.
    #[must_use]
    pub fn with_account_names(mut self, names: Arc<dyn crate::files::AccountNames>) -> Self {
        self.account_names = Some(names);
        self
    }

    /// With the lake's objects that a file source's files land in
    /// (decision 0114); without them a landing answers `503`.
    #[must_use]
    pub fn with_lake_files(mut self, lake: Arc<dyn crate::files_api::LakeFiles>) -> Self {
        self.lake_files = Some(lake);
        self
    }

    /// A files source's routes (decision 0114): its files, where they are,
    /// and its page's sets (amendment of 2026-12-24).
    /// A source's loads' watch (decision 0115) and its quality dashboard's
    /// check (decision 0116): both written in the source's document.
    fn watch_routes(&self, s: &SourceServices) -> Router {
        crate::load_watch_api::routes(s.pool.clone(), self.watch.clone(), s.catalog.clone()).merge(
            crate::source_dashboard_api::routes(
                s.pool.clone(),
                self.watch.documents.clone(),
                s.catalog.clone(),
                crate::source_dashboard_api::Reports::global(),
            ),
        )
    }

    fn files_routes(&self, s: &SourceServices) -> Router {
        crate::files_api::routes_full(
            s.pool.clone(),
            (self.lake_files.clone(), self.locations.clone()),
            self.account_names.clone(),
        )
        .merge(crate::files_location_api::routes(
            s.pool.clone(),
            self.locations.clone(),
        ))
        .merge(crate::files_sets_api::routes(
            crate::files_sets_api::Ports {
                pool: s.pool.clone(),
                catalog: s.catalog.clone(),
                lake: self.lake_files.clone(),
                locations: self.locations.clone(),
                layers: self.layers.clone(),
            },
        ))
    }

    /// With the adapter to files sources' buckets (decision 0114,
    /// amendment of 2026-12-22); without it a source over a bucket is not
    /// read.
    #[must_use]
    pub fn with_locations(mut self, l: Arc<dyn crate::files_location::Locations>) -> Self {
        self.locations = Some(l);
        self
    }

    /// With the core's layers buckets: a files source's location says how
    /// far its bucket is from taking datasets (decision 0114).
    #[must_use]
    pub fn with_layers(mut self, l: Arc<dyn crate::layers_install::LakeLayers>) -> Self {
        self.layers = Some(l);
        self
    }

    /// With the loads' watch (decision 0115): the sources' documents in
    /// the catalog and the bell; without it the defaults judge, unwritable.
    #[must_use]
    pub fn with_load_watch(mut self, watch: Arc<crate::load_watch::Watch>) -> Self {
        self.watch = watch;
        self
    }

    /// With the owner links' routes for administrators (decision 0098).
    #[must_use]
    pub fn with_links(mut self, links: Arc<Linker>) -> Self {
        self.links = Some(links);
        self
    }

    /// With the campaigns' routes (decision 0098, point 8).
    #[must_use]
    pub fn with_campaigns(mut self, services: CampaignServices) -> Self {
        self.campaigns = Some(services);
        self
    }

    /// With the bundle route for job runners (decision 0090, point 2).
    #[must_use]
    pub fn with_bundles(mut self, pool: PgPool, services: BundleServices) -> Self {
        self.bundles = Some((pool, services));
        self
    }

    /// With the route that gives a run's job runner its Trino tokens
    /// (decision 0090, point 7.1).
    #[must_use]
    pub fn with_run_tokens(mut self, pool: PgPool, services: RunTokenServices) -> Self {
        self.run_tokens = Some((pool, services));
        self
    }

    /// With the route that gives a run's job runner its source's secrets
    /// (decision 0090, point 7.5).
    #[must_use]
    pub fn with_run_sources(mut self, pool: PgPool, services: RunSourceServices) -> Self {
        self.run_sources = Some((pool, services));
        self
    }

    /// With the route that takes a run's report from its job runner
    /// (decision 0090, rulings 75 and 76).
    #[must_use]
    pub fn with_run_reports(mut self, pool: PgPool, services: RunReportServices) -> Self {
        self.run_reports = Some((pool, services));
        self
    }

    /// With the configuration releases' routes for people (decision 0096).
    #[must_use]
    pub fn with_releases(mut self, catalog: Arc<dyn ReleaseCatalog>, store: ReleaseStore) -> Self {
        self.releases = Some((catalog, store));
        self
    }

    /// With where the map form publishes new datasets (decision 0111).
    #[must_use]
    pub fn with_map_drafts(mut self, drafts: Arc<dyn crate::job_map::Drafts>) -> Self {
        self.map_drafts = Some(drafts);
        self
    }

    /// With the drafts' routes for people, over the catalog.
    #[must_use]
    pub fn with_drafts(mut self, drafts: Arc<dyn DraftCatalog>) -> Self {
        self.drafts = Some(drafts);
        self
    }
}

/// A migration of `migrations/<name>.sql`, by its name.
macro_rules! migration {
    ($name:literal) => {
        Migration::new(
            $name,
            include_str!(concat!("../migrations/", $name, ".sql")),
        )
    };
}

impl Module for QualityModule {
    fn name(&self) -> &'static str {
        "quality"
    }

    fn migrations(&self) -> Vec<Migration> {
        // One baseline when the module left the core (decision 0107); each
        // migration after it only adds (`cargo xtask migrations`).
        vec![
            migration!("0001_baseline"),
            migration!("0002_source_databases"),
            migration!("0003_cut_origins"),
            migration!("0004_load_ranges"),
            migration!("0005_campaign_withdrawn"),
            migration!("0006_campaign_progress_job"),
            migration!("0007_advisor_delegations"),
            migration!("0008_source_seed_events"),
            migration!("0009_owners"),
            migration!("0010_map_form"),
            migration!("0011_map_discards"),
            migration!("0012_dataset_deletions"),
            migration!("0013_jobs_without_engine"),
            migration!("0014_key_checks"),
            migration!("0015_file_sources"),
            migration!("0016_files_rows_and_deletions"),
            migration!("0017_files_by_name"),
            migration!("0018_files_locations"),
            migration!("0019_files_picks_source"),
            migration!("0020_dataset_buckets"),
            migration!("0021_files_sets"),
            migration!("0022_file_events"),
            migration!("0023_load_monitoring"),
            migration!("0024_load_empty_verdict"),
            migration!("0025_notifications"),
            migration!("0026_reference_refusals"),
            migration!("0027_release_sources"),
            migration!("0028_load_measures"),
            migration!("0029_retired_layers_buckets"),
            migration!("0030_retired_buckets_namespace"),
            migration!("0031_process_forgets"),
            migration!("0032_layout_changes"),
            migration!("0033_declared_layouts"),
            migration!("0034_file_checker_and_cut_request"),
            migration!("0035_cut_wait_until"),
            migration!("0036_source_engines"),
            migration!("0037_source_engine_unread"),
            migration!("0038_setup_forgets"),
            migration!("0039_config_stages"),
        ]
    }

    /// Its jobs and schedules, counted on the pool its routes use.
    fn drain(&self) -> Option<Arc<dyn Drain>> {
        let pool = self.sources.as_ref()?.pool.clone();
        Some(Arc::new(QualityDrain::new(pool)))
    }

    fn router(&self) -> Router {
        let workers = Router::new();
        let workers = match &self.bundles {
            Some((pool, services)) => {
                workers.merge(bundle_api::routes(pool.clone(), services.clone()))
            }
            None => workers,
        };
        let workers = match &self.run_tokens {
            Some((pool, services)) => {
                workers.merge(run_token_api::routes(pool.clone(), services.clone()))
            }
            None => workers,
        };
        let workers = match &self.run_sources {
            Some((pool, services)) => {
                workers.merge(run_source_api::routes(pool.clone(), services.clone()))
            }
            None => workers,
        };
        match &self.run_reports {
            Some((pool, services)) => {
                workers.merge(run_report_api::routes(pool.clone(), services.clone()))
            }
            None => workers,
        }
    }

    fn openapi(&self) -> utoipa::openapi::OpenApi {
        let mut doc = <source_api::SourceDoc as utoipa::OpenApi>::openapi();
        doc.merge(<cut_api::CutDoc as utoipa::OpenApi>::openapi());
        doc.merge(<dataset_api::DatasetDoc as utoipa::OpenApi>::openapi());
        doc.merge(<schedule_api::ScheduleDoc as utoipa::OpenApi>::openapi());
        doc.merge(<map_api::MapDoc as utoipa::OpenApi>::openapi());
        doc.merge(<crate::map_open::MapOpenDoc as utoipa::OpenApi>::openapi());
        doc.merge(<tables_api::TablesDoc as utoipa::OpenApi>::openapi());
        doc.merge(<lake_tables::LakeTablesDoc as utoipa::OpenApi>::openapi());
        doc.merge(<draft_api::DraftDoc as utoipa::OpenApi>::openapi());
        doc.merge(<rules_api::RulesDoc as utoipa::OpenApi>::openapi());
        doc.merge(<crate::rules_format::FormatDoc as utoipa::OpenApi>::openapi());
        doc.merge(<edit_api::EditDoc as utoipa::OpenApi>::openapi());
        doc.merge(<deploy_api::DeployDoc as utoipa::OpenApi>::openapi());
        doc.merge(<split_api::SplitDoc as utoipa::OpenApi>::openapi());
        doc.merge(<field_api::FieldDoc as utoipa::OpenApi>::openapi());
        doc.merge(<load_api::LoadDoc as utoipa::OpenApi>::openapi());
        doc.merge(<crate::derived_api::DerivedDoc as utoipa::OpenApi>::openapi());
        doc.merge(<crate::owner_codes_api::OwnerCodesDoc as utoipa::OpenApi>::openapi());
        doc.merge(<crate::derived_check::DerivedCheckDoc as utoipa::OpenApi>::openapi());
        doc.merge(<crate::owners_dashboard_api::OwnersDashboardDoc as utoipa::OpenApi>::openapi());
        doc.merge(<crate::relations_api::RelationsDoc as utoipa::OpenApi>::openapi());
        doc.merge(<crate::rule_alerts::RuleAlertsDoc as utoipa::OpenApi>::openapi());
        doc.merge(<draft_history::HistoryDoc as utoipa::OpenApi>::openapi());
        doc.merge(<rule_test::TestDoc as utoipa::OpenApi>::openapi());
        doc.merge(<records_api::RecordsDoc as utoipa::OpenApi>::openapi());
        doc.merge(<console_api::ConsoleDoc as utoipa::OpenApi>::openapi());
        doc.merge(<delete_api::DeleteDoc as utoipa::OpenApi>::openapi());
        doc.merge(<crate::bucket_leftovers::LeftoversDoc as utoipa::OpenApi>::openapi());
        doc.merge(<crate::dataset_delete_api::DatasetDeleteDoc as utoipa::OpenApi>::openapi());
        doc.merge(<sla_api::SlaDoc as utoipa::OpenApi>::openapi());
        doc.merge(<owner_links_api::OwnerLinksDoc as utoipa::OpenApi>::openapi());
        doc.merge(<crate::owner_labels::OwnerLabelsDoc as utoipa::OpenApi>::openapi());
        doc.merge(<crate::owner_delegations::OwnerDelegationsDoc as utoipa::OpenApi>::openapi());
        doc.merge(<campaigns_api::CampaignsDoc as utoipa::OpenApi>::openapi());
        doc.merge(<crate::seed_history::SeedHistoryDoc as utoipa::OpenApi>::openapi());
        doc.merge(<crate::map_form::api::MapFormDoc as utoipa::OpenApi>::openapi());
        doc.merge(<crate::files_api::FilesDoc as utoipa::OpenApi>::openapi());
        doc.merge(<crate::files_location_api::LocationDoc as utoipa::OpenApi>::openapi());
        doc.merge(<crate::files_layouts_api::LayoutsDoc as utoipa::OpenApi>::openapi());
        doc.merge(<crate::files_cut_api::CutFilesDoc as utoipa::OpenApi>::openapi());
        doc.merge(<crate::files_sets_api::SetsDoc as utoipa::OpenApi>::openapi());
        doc.merge(<crate::load_watch_api::MonitoringDoc as utoipa::OpenApi>::openapi());
        doc.merge(<crate::source_dashboard_api::SourceDashboardDoc as utoipa::OpenApi>::openapi());
        doc
    }

    fn user_router(&self) -> Router {
        // Without a catalog the drafts' routes are still served, and say
        // so: `503 catalog_not_configured` (decision 0026).
        let d: Arc<dyn DraftCatalog> = match &self.drafts {
            Some(d) => d.clone(),
            None => Arc::new(Unconfigured),
        };
        let drafts_catalog = d.clone();
        let drafts = draft_api::routes(d.clone(), self.sources.as_ref().map(|s| s.pool.clone()))
            .merge(rules_api::routes(d.clone()))
            .merge(crate::rules_format::routes())
            .merge(edit_api::routes(d.clone()))
            .merge(deploy_api::routes(d.clone()))
            .merge(split_api::routes(d.clone()))
            .merge(field_api::routes(d.clone()))
            .merge(load_api::routes(
                d.clone(),
                self.sources.as_ref().map(|s| s.pool.clone()),
            ))
            .merge(crate::owners_dashboard_api::routes(
                d.clone(),
                self.sources.as_ref().map(|s| s.pool.clone()),
            ))
            .merge(crate::relations_api::routes(d.clone()))
            .merge(crate::derived_api::routes(d.clone()))
            .merge(crate::owner_codes_api::routes(d.clone()))
            .merge(crate::rule_alerts::routes(
                self.sources.as_ref().map(|s| s.pool.clone()),
            ))
            .merge(draft_history::routes(d.clone()));
        // A rule's test reads the catalog (to lint) and queues a job;
        // deleting reaches the catalog, PostgreSQL and the lake (0055).
        let tests = match &self.sources {
            Some(s) => rule_test::routes(s.pool.clone(), d.clone())
                .merge(delete_api::routes(
                    s.pool.clone(),
                    s.catalog.clone(),
                    self.tables.clone(),
                ))
                .merge(crate::dataset_delete_api::routes(
                    s.pool.clone(),
                    d,
                    s.catalog.clone(),
                    self.tables.clone(),
                    self.map_drafts.clone(),
                )),
            None => Router::new(),
        };
        let drafts = match &self.releases {
            Some((catalog, store)) => drafts
                .merge(config_release_api::routes(catalog.clone(), store.clone()))
                .merge(crate::config_stages_api::routes(
                    catalog.clone(),
                    store.clone(),
                ))
                .merge(crate::config_export_api::routes(
                    catalog.clone(),
                    store.clone(),
                )),
            None => drafts,
        };
        let drafts = match &self.links {
            Some(links) => drafts
                .merge(owner_links_api::routes(links.clone()))
                .merge(crate::owner_delegations::routes(links.clone())),
            None => drafts,
        };
        let drafts = match &self.campaigns {
            Some(c) => drafts.merge(campaigns_api::routes(c.clone())),
            None => drafts,
        };
        drafts.merge(tests).merge(match &self.sources {
            Some(s) => source_api::routes_full(
                s.pool.clone(),
                s.sealer.clone(),
                s.catalog.clone(),
                (self.lake_files.clone(), self.locations.clone()),
            )
            .merge(crate::seed_history::routes(s.pool.clone()))
            .merge(self.watch_routes(s))
            .merge(self.files_routes(s))
            .merge(cut_api::routes(s.pool.clone(), s.catalog.clone()))
            .merge(dataset_api::routes(s.pool.clone(), s.catalog.clone()))
            .merge(sla_api::routes(s.pool.clone(), s.catalog.clone()))
            .merge(crate::owner_labels::routes(s.catalog.clone()))
            .merge(schedule_api::routes(s.pool.clone(), s.catalog.clone()))
            .merge(map_api::routes(
                s.pool.clone(),
                self.patterns.clone(),
                s.catalog.clone(),
            ))
            .merge(crate::map_open::routes(s.pool.clone()))
            .merge(crate::map_form::api::routes(
                s.pool.clone(),
                drafts_catalog.clone(),
                self.map_drafts.clone(),
                self.patterns.clone(),
            ))
            .merge(tables_api::routes(s.pool.clone()))
            .merge(records_api::routes(s.pool.clone(), s.catalog.clone()))
            .merge(console_api::routes(s.pool.clone()))
            .merge(entity_lookup_api::routes(s.pool.clone(), s.sealer.clone()))
            .merge(lake_tables::routes(s.pool.clone(), self.tables.clone())),
            None => Router::new(),
        })
    }
}

//! The server's `JobCompiler` (decision 0090, amendment A1 point 2): it
//! gathers a job's input from PostgreSQL and compiles it with the pure
//! `quality-jobs`. Kinds not compiled yet are refused as
//! `kind_not_compiled`.

mod across;
mod campaigns;
mod catalog;
mod columns;
mod derive;
mod directory;
mod domains;
mod files;
mod key_check;
mod kinds;
mod layers;
mod loads;
mod maintain;
mod retract;

use std::collections::BTreeMap;
use std::sync::Arc;

use quality::bundle::Bundle;
use quality::bundle_api::{CompileRefused, JobCompiler, JobRequest};
use quality::catalog::Catalog;
use quality::job_inputs::{
    as_in_bronze, backfill_facts, bronze_columns, dataset_slas, evaluate_facts, next_run_seq,
    source_columns, FactsError,
};
use quality::layers_bucket::{relocate_bundle, Catalogs, Placement};
use quality::manifest::ManifestStore;
use quality::mapping::Mapping;
use quality_jobs::{
    AtSnapshots, CompileError, EvaluateInput, ExtractInput, Job, MapInput, PrepareInput,
    RecordsInput, ReferencePin, SlasInput, TestRuleInput,
};
use quality_rules_trino::{Sla, TablePath};
use quality_store::PgPool;

pub(crate) use across::{pieces_of, window_of};

/// The window method's most distinct values when `QD_EXACT_SORT_LIMIT` is
/// not set (decision 0090, point 8.3: to be measured per tier).
const EXACT_SORT_LIMIT: u64 = 1_000_000;

pub(crate) struct TrinoJobs {
    pub(crate) pool: PgPool,
    /// The catalog's `main`, which an evaluate's mapping and rules come from.
    pub(crate) catalog: Option<Arc<dyn Catalog>>,
    /// The runs' manifests, which a backfill is pinned to.
    pub(crate) manifests: Option<Arc<dyn ManifestStore>>,
}

fn exact_sort_limit() -> u64 {
    std::env::var("QD_EXACT_SORT_LIMIT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(EXACT_SORT_LIMIT)
}

fn lake(namespace: String, table: String) -> TablePath {
    TablePath {
        catalog: "lake".into(),
        namespace,
        table,
    }
}

fn database(e: impl std::fmt::Display) -> CompileRefused {
    tracing::error!("job compile: {e}");
    CompileRefused("internal")
}

/// How many key ranges an extract reads at once (`QD_EXTRACT_RANGES`,
/// point 9): 1, one scan, unless set; T20 saw no speed-up on one node.
fn extract_ranges() -> u32 {
    std::env::var("QD_EXTRACT_RANGES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1)
}

fn facts(e: FactsError) -> CompileRefused {
    match e {
        FactsError::Refused(class) => CompileRefused(class),
        FactsError::Failed(e) => database(e),
    }
}

fn refused(e: CompileError) -> CompileRefused {
    match e {
        CompileError::Incomplete(what) => {
            tracing::warn!(what, "job compile: the job is incomplete");
            CompileRefused("job_incomplete")
        }
        CompileError::Statement(e) => {
            tracing::error!("job compile: {e:?}");
            CompileRefused("compile_failed")
        }
    }
}

#[async_trait::async_trait]
impl JobCompiler for TrinoJobs {
    /// The job compiled against `qd-lake`'s catalogs, then moved to its
    /// datasets' buckets (decision 0114, layers per bucket): its own
    /// dataset's and each reference's. A `prepare` first records where its
    /// dataset lives (its mapping's `bucket`), refused when that differs.
    async fn compile(&self, run: &str, job: &JobRequest) -> Result<Bundle, CompileRefused> {
        if job.kind == "prepare" {
            if let Some(dataset) = job.dataset.as_deref() {
                self.record_bucket(dataset).await?;
            }
        }
        let mut bundle = self.compile_here(run, job).await?;
        if !layers::stays_in_place(&job.kind, job.dataset.is_some()) {
            // Every bucketed dataset by name, its own included: its own
            // `<d>_bronze` / `<d>_silver` move by name as a reference's do.
            let others = quality::dataset_buckets::catalogs(&self.pool)
                .await
                .map_err(database)?;
            let own = job
                .dataset
                .as_deref()
                .and_then(|d| others.get(d).cloned())
                .unwrap_or_else(Catalogs::platform);
            relocate_bundle(&mut bundle, &Placement { own, others });
        }
        Ok(bundle)
    }
}

impl TrinoJobs {
    async fn compile_here(&self, run: &str, job: &JobRequest) -> Result<Bundle, CompileRefused> {
        let cut = job.cut.map(|c| c.format("%Y-%m-%d").to_string());
        let mut j = Job {
            run,
            kind: &job.kind,
            dataset: job.dataset.as_deref(),
            cut: cut.as_deref(),
            attempt: job.attempt,
            run_seq: None,
            catalog_commit: None,
        };
        if quality::gold_install::NEEDS_GOLD.contains(&job.kind.as_str())
            && !quality::gold_install::installed(&self.pool)
                .await
                .map_err(database)?
        {
            return Err(CompileRefused("gold_not_installed"));
        }
        match job.kind.as_str() {
            "retract" => self.retract(j).await,
            "slas" => {
                let dataset = j.dataset.ok_or(CompileRefused("job_incomplete"))?;
                // Its queues chart rows win over the cut's earlier writes.
                j.run_seq = Some(next_run_seq(&self.pool).await.map_err(database)?);
                let slas = dataset_slas(&self.pool, dataset)
                    .await
                    .map_err(database)?
                    .into_iter()
                    .filter_map(|s| {
                        Some(Sla {
                            dimension: s.dimension,
                            group: s.grp,
                            days: u32::try_from(s.days).ok()?,
                        })
                    })
                    .collect();
                quality_jobs::slas(&j, &SlasInput { slas }).map_err(refused)
            }
            quality::campaigns::progress::JOB_KIND => self.campaign_progress(j, job).await,
            quality::map_form::dashboard::JOB_KIND => {
                let catalog = self.catalog.as_deref();
                let w =
                    quality::map_form::dashboard::compiled(&self.pool, catalog, j.run, j.dataset)
                        .await
                        .map_err(CompileRefused)?;
                quality_jobs::dataset_dashboard(&j, w.shown, &w.title).map_err(refused)
            }
            "evaluate" => self.evaluate(j, job).await,
            "backfill" => self.backfill(j, job).await,
            "prepare" => self.prepare(j).await,
            "maintain" => self.maintain(j).await,
            "extract" => self.extract_any(j).await,
            quality::bundle::FINGERPRINT => self.fingerprint(j).await,
            "derive" => self.derive(j, job).await,
            quality::bundle::DOMAINS => self.domains(j, job).await,
            quality::bundle::DIRECTORY => self.directory(j, job).await,
            "tables" => self.tables(j, job).await,
            "catalog" => self.catalog(j, job).await,
            quality::bundle::INSTALL => self.install(j).await,
            // A map form's key check rides either (decision 0111).
            "records" | "test_rule" => match self.key_check(&j).await? {
                Some(check) => self.compile_key_check(j, job, check).await,
                None if job.kind == "records" => self.records(j, job).await,
                None => self.test_rule(j).await,
            },
            "map" => self.map(j, job).await,
            "entity_key" => {
                let datasets = quality::entity_lookup_api::datasets_of(&self.pool, j.run)
                    .await
                    .map_err(facts)?;
                // Each dataset's entities are in its bucket's gold.
                let buckets = quality::dataset_buckets::catalogs(&self.pool)
                    .await
                    .map_err(database)?;
                quality_jobs::entity_key(&j, &datasets, &buckets).map_err(refused)
            }
            "query" => {
                let c = quality::console_run::job_of(&self.pool, j.run)
                    .await
                    .map_err(facts)?;
                quality_jobs::console(&j, &c.sql).map_err(refused)
            }
            _ => Err(CompileRefused("kind_not_compiled")),
        }
    }
}

/// Whether a SQL Server source's own listing names the databases its login
/// may read (decision 0108), through its catalog's `system.query`, which
/// engine-trino's access rules let `job_source_<key>` run on its own
/// catalog only (orchestrator `trino-rules`, branch `source-system-query`).
const DISCOVER_DATABASES: bool = true;

impl TrinoJobs {
    /// The dataset's mapping at the catalog's `main` now, and its commit.
    async fn mapping(&self, dataset: &str) -> Result<(Mapping, String), CompileRefused> {
        let catalog = self
            .catalog
            .as_deref()
            .ok_or(CompileRefused("catalog_not_configured"))?;
        let snapshot = catalog
            .snapshot(dataset)
            .await
            .map_err(database)?
            .ok_or(CompileRefused("no_mapping"))?;
        let mapping =
            Mapping::parse(&snapshot.mapping).map_err(|_| CompileRefused("mapping_invalid"))?;
        Ok((mapping, snapshot.commit))
    }

    /// A source's listing from its Trino catalog (ruling 68), its system
    /// schemas left out.
    async fn tables(&self, j: Job<'_>, job: &JobRequest) -> Result<Bundle, CompileRefused> {
        let source = job
            .source
            .as_deref()
            .ok_or(CompileRefused("job_incomplete"))?;
        // The job's source is a catalog's key (decision 0108): the source's
        // own database, which also names the databases its login may read
        // on SQL Server, or another database of its server.
        let target = quality::source_catalog::resolve(&self.pool, source)
            .await
            .map_err(database)?
            .ok_or(CompileRefused("no_source"))?;
        let driver = quality::source_store::driver_of(&self.pool, &target.source)
            .await
            .map_err(database)?
            .ok_or(CompileRefused("no_source"))?;
        let system = quality::source_tables::system_schemas(&driver);
        let databases =
            DISCOVER_DATABASES && kinds::lists_databases(&driver) && target.database.is_none();
        quality_jobs::tables(&j, source, system, databases).map_err(refused)
    }

    /// A page of a source table's records (ruling 79), as its job asked.
    async fn records(&self, j: Job<'_>, job: &JobRequest) -> Result<Bundle, CompileRefused> {
        let r = quality::records_run::job_of(&self.pool, j.run)
            .await
            .map_err(facts)?;
        if job.source.as_deref() != Some(r.source.as_str()) {
            return Err(CompileRefused("job_incomplete"));
        }
        let (schema, table) = r
            .ask
            .schema_and_table()
            .map_err(|_| CompileRefused("page_invalid"))?;
        let input = RecordsInput {
            source: &r.source,
            schema,
            table,
            columns: &r.columns,
            binary: &r.binary,
            order: r.ask.order.as_deref().map(|o| (o, r.ask.descending)),
            page: r.ask.page,
        };
        quality_jobs::records(&j, &input).map_err(refused)
    }

    /// A person's rules test on the asked cut (ruling 83), from the text
    /// its job carries, against the mapping on the catalog's `main`.
    async fn test_rule(&self, j: Job<'_>) -> Result<Bundle, CompileRefused> {
        let catalog = self
            .catalog
            .as_deref()
            .ok_or(CompileRefused("catalog_not_configured"))?;
        let f = quality::test_rule_run::facts_of(&self.pool, catalog, j.run)
            .await
            .map_err(facts)?;
        let cut = f.cut.format("%Y-%m-%d").to_string();
        if j.dataset != Some(f.dataset.as_str()) || j.cut != Some(cut.as_str()) {
            return Err(CompileRefused("job_incomplete"));
        }
        let (ns, table) = quality::layers::silver(&f.mapping).ok_or(CompileRefused("no_silver"))?;
        let j = Job {
            catalog_commit: Some(&f.commit),
            ..j
        };
        let ref_pieces = f
            .references
            .iter()
            .map(|r| pieces_of(r.across.as_ref()))
            .collect::<Result<Vec<_>, _>>()?;
        let references: Vec<ReferencePin<'_>> = f
            .references
            .iter()
            .zip(&ref_pieces)
            .map(|(r, p)| ReferencePin {
                name: &r.name,
                silver: lake(r.namespace.clone(), r.table.clone()),
                load: r.load.as_deref(),
                across: window_of(r.across.as_ref(), p.as_ref()),
            })
            .collect();
        let pieces = pieces_of(f.across.as_ref())?;
        let input = TestRuleInput {
            rules: &f.rules,
            tables: &f.tables,
            references: &references,
            silver: lake(ns, table),
            load: f.load.as_deref(),
            across: window_of(f.across.as_ref(), pieces.as_ref()),
            key: &f.mapping.key,
            columns: &f.columns,
            each: f.each,
        };
        quality_jobs::test_rule(&j, &input).map_err(refused)
    }

    /// A source table's profile for a map (ruling 79), as its job asked.
    async fn map(&self, j: Job<'_>, job: &JobRequest) -> Result<Bundle, CompileRefused> {
        let m = quality::map_run::job_of(&self.pool, j.run)
            .await
            .map_err(facts)?;
        if job.source.as_deref() != Some(m.source.as_str())
            || job.dataset.as_deref() != Some(m.dataset.as_str())
        {
            return Err(CompileRefused("job_incomplete"));
        }
        let columns: Vec<String> = m.columns.iter().map(|c| c.name.clone()).collect();
        let patterns: Vec<&str> = m.patterns.all().iter().map(|(_, p)| *p).collect();
        let input = MapInput {
            source: &m.source,
            schema: &m.schema,
            table: &m.name,
            columns: &columns,
            sample: m.sample,
            patterns: &patterns,
            owner_keys: &m.owner_keys,
        };
        quality_jobs::map(&j, &input).map_err(refused)
    }

    /// An extract of the mapped source table into bronze (ruling 67).
    async fn extract(&self, j: Job<'_>) -> Result<Bundle, CompileRefused> {
        let dataset = j.dataset.ok_or(CompileRefused("job_incomplete"))?;
        let (mapping, commit) = self.mapping(dataset).await?;
        let listed = source_columns(&self.pool, &mapping).await.map_err(facts)?;
        // Cast to the types bronze has: a source column whose type changed
        // since bronze was made is read as bronze keeps it.
        let bronze = bronze_columns(&self.pool, dataset).await.map_err(facts)?;
        let listed = as_in_bronze(listed, &bronze);
        let all_listed = listed.clone();
        let columns = columns::mapped(&mapping, listed);
        let from = mapping
            .from
            .as_ref()
            .ok_or(CompileRefused("mapping_has_no_source"))?;
        // Another database of the source's server is read by its own
        // catalog (decision 0108), made when it was listed.
        let source = self.source_table(&from.value).await?;
        // Where this cut reads from, as the properties show it (point 5).
        if let Some(cut) = j.cut {
            let (source, table) = (&from.value.source, &from.value.table);
            quality::source_catalog::record_origin(&self.pool, dataset, cut, source, table)
                .await
                .map_err(database)?;
        }
        let (bronze_ns, bronze_table) = quality::layers::bronze(&mapping);
        let j = Job {
            catalog_commit: Some(&commit),
            ..j
        };
        let split = columns::split_key(&mapping, &columns).map(|k| (k, extract_ranges()));
        let mut window = columns::window(&mapping, &columns).map_err(CompileRefused)?;
        let mut also: Vec<(quality_rules_trino::Cut, quality_rules_trino::Cut)> = Vec::new();
        // An incremental load reads only its days (decision 0109).
        if let (Some(inc), Some(cut), Some(w)) = (mapping.incremental(), j.cut, window.as_mut()) {
            let (days, extra) = self.incremental_read(dataset, (cut, j.run), &inc).await?;
            w.days = days;
            also = extra;
        }
        if let Some(w) = window.as_mut() {
            w.also = &also;
        }
        // A keyed load (decision 0109) reads the whole table, or what
        // changed since its last accepted load: the rows its field moved
        // (`upsert`), or the changes its source's log kept (`cdc`).
        let slot =
            quality_rules_trino::slot_name(dataset).map_err(|_| CompileRefused("internal"))?;
        let mut changed: Option<quality::load_keyed::KeyedRead> = None;
        if let (Some(keyed), Some(cut)) = (mapping.keyed(), j.cut) {
            let (read, since) = self.keyed_read(dataset, (cut, j.run), &keyed).await?;
            if let Some(days) = since {
                let (_, column) = keyed.changed.ok_or(CompileRefused("internal"))?;
                let listed = columns
                    .iter()
                    .find(|(n, _)| quality::mapping::same_name(column, n))
                    .map(|(n, _)| n.as_str())
                    .ok_or(CompileRefused("load_field_not_listed"))?;
                window = Some(quality_rules_trino::SourceWindow {
                    column: listed,
                    days,
                    also: &[],
                });
            }
            changed = Some(read);
        }
        let key_columns: Vec<&str> = mapping
            .keyed()
            .map(|k| k.key.iter().map(|(_, c)| *c).collect())
            .unwrap_or_default();
        let source_columns = columns::spelled(&mapping, &columns);
        let driver = self.driver(&from.value.source).await?;
        windowless_incremental(&mapping, driver.as_deref())?;
        let version = mapping.keyed().and_then(|k| k.version);
        let (mut changes, mut counted) = (None, None);
        if let Some(quality::load_keyed::KeyedRead::Changes { from: v0, to: v1 }) = changed {
            match version {
                Some(v) => {
                    let counter = columns::counter(&all_listed, v, driver.as_deref())
                        .map_err(CompileRefused)?;
                    counted = Some(quality_rules_trino::Counted {
                        table: &source,
                        counter,
                        columns: &source_columns,
                        from: v0,
                        to: v1,
                    });
                }
                None => {
                    changes = Some(quality_rules_trino::Changes {
                        table: &source,
                        log: kinds::change_log(driver.as_deref(), &slot)?,
                        key: &key_columns,
                        columns: &source_columns,
                        from: v0,
                        to: v1,
                    });
                }
            }
        }
        let input = ExtractInput {
            source: source.clone(),
            bronze: lake(bronze_ns, bronze_table),
            columns: &columns,
            split,
            window,
            changes,
            counted,
        };
        quality_jobs::extract(&j, &input).map_err(refused)
    }

    /// What an extract needs of the dataset's source before it reads
    /// (decision 0109): its fingerprint per day of the window, for an
    /// incremental load taking corrections by it, or its change version,
    /// for a `cdc` one (a PostgreSQL slot advanced first to the last
    /// accepted load's position). SQL Server and PostgreSQL only.
    async fn fingerprint(&self, j: Job<'_>) -> Result<Bundle, CompileRefused> {
        use quality::mapping::{Corrections, LoadStrategy};
        let dataset = j.dataset.ok_or(CompileRefused("job_incomplete"))?;
        let (mapping, commit) = self.mapping(dataset).await?;
        let days = mapping
            .incremental()
            .filter(|i| i.corrections == Corrections::Fingerprint);
        let cdc = mapping.strategy() == LoadStrategy::Cdc;
        let version = mapping.keyed().and_then(|k| k.version);
        if days.is_none() && !cdc && version.is_none() {
            return Err(CompileRefused("no_fingerprint"));
        }
        let from = mapping
            .from
            .as_ref()
            .ok_or(CompileRefused("mapping_has_no_source"))?;
        // An `upsert` by version reads its counter's bound, on any engine
        // for an integer.
        if let Some(version) = version {
            let driver = self.driver(&from.value.source).await?;
            let listed = source_columns(&self.pool, &mapping).await.map_err(facts)?;
            let counter =
                columns::counter(&listed, version, driver.as_deref()).map_err(CompileRefused)?;
            let source = self.source_table(&from.value).await?;
            let j = Job {
                catalog_commit: Some(&commit),
                ..j
            };
            let probe = quality_jobs::Probe::Counter { counter };
            let input = quality_jobs::FingerprintInput { source, probe };
            return quality_jobs::fingerprint(&j, &input).map_err(refused);
        }
        let engine = kinds::fingerprint_engine(self.driver(&from.value.source).await?.as_deref())?;
        let listed = source_columns(&self.pool, &mapping).await.map_err(facts)?;
        let columns = columns::mapped(&mapping, listed);
        let source = self.source_table(&from.value).await?;
        let names: Vec<&str> = match engine {
            quality_jobs::Engine::SqlServer => columns.iter().map(|(n, _)| n.as_str()).collect(),
            quality_jobs::Engine::Postgres => columns
                .iter()
                .filter_map(|(n, _)| columns::source_name(&mapping, n))
                .collect(),
        };
        let slot =
            quality_rules_trino::slot_name(dataset).map_err(|_| CompileRefused("internal"))?;
        let probe = match days {
            Some(inc) => {
                let column = match engine {
                    quality_jobs::Engine::SqlServer => columns
                        .iter()
                        .find(|(n, _)| quality::mapping::same_name(inc.column, n))
                        .map(|(n, _)| n.as_str())
                        .ok_or(CompileRefused("window_column_not_listed"))?,
                    quality_jobs::Engine::Postgres => inc.column,
                };
                quality_jobs::Probe::Days {
                    engine,
                    column,
                    columns: &names,
                    days: inc.days,
                }
            }
            None => {
                let cut: chrono::NaiveDate = j
                    .cut
                    .ok_or(CompileRefused("job_incomplete"))?
                    .parse()
                    .map_err(|_| CompileRefused("job_incomplete"))?;
                let (log, advance) = match engine {
                    quality_jobs::Engine::SqlServer => {
                        (quality_rules_trino::ChangeLog::ChangeTracking, None)
                    }
                    quality_jobs::Engine::Postgres => {
                        let loaded = quality::load_keyed::loaded(&self.pool, dataset, cut)
                            .await
                            .map_err(database)?;
                        let last = loaded
                            .iter()
                            .filter(|l| l.cut < cut)
                            .filter_map(|l| l.to_version)
                            .next_back();
                        (
                            quality_rules_trino::ChangeLog::LogicalDecoding { slot: &slot },
                            last,
                        )
                    }
                };
                quality_jobs::Probe::Version { log, advance }
            }
        };
        let j = Job {
            catalog_commit: Some(&commit),
            ..j
        };
        let input = quality_jobs::FingerprintInput { source, probe };
        quality_jobs::fingerprint(&j, &input).map_err(refused)
    }

    /// A source's driver (`sqlserver`, `postgres`, …).
    async fn driver(&self, source: &str) -> Result<Option<String>, CompileRefused> {
        sqlx::query_scalar("SELECT driver FROM quality.sources WHERE name = $1")
            .bind(source)
            .fetch_optional(&self.pool)
            .await
            .map_err(database)
    }

    /// The source's table through its database's catalog (decision 0108),
    /// made when it was listed.
    async fn source_table(
        &self,
        from: &quality::mapping::ReadFrom,
    ) -> Result<TablePath, CompileRefused> {
        let (schema, table) = from.schema_and_table();
        let schema = schema.ok_or(CompileRefused("source_table_has_no_schema"))?;
        let key = quality::source_catalog::key_of(&self.pool, &from.source, from.database(), false)
            .await
            .map_err(database)?
            .ok_or(CompileRefused("source_database_not_listed"))?;
        Ok(TablePath {
            catalog: format!("src_{key}"),
            namespace: schema.to_owned(),
            table: table.to_owned(),
        })
    }

    /// A prepare from the dataset's mapping at the catalog's `main` now.
    async fn prepare(&self, j: Job<'_>) -> Result<Bundle, CompileRefused> {
        let dataset = j.dataset.ok_or(CompileRefused("job_incomplete"))?;
        let catalog = self
            .catalog
            .as_deref()
            .ok_or(CompileRefused("catalog_not_configured"))?;
        let snapshot = catalog
            .snapshot(dataset)
            .await
            .map_err(database)?
            .ok_or(CompileRefused("no_mapping"))?;
        let mapping = quality::mapping::Mapping::parse(&snapshot.mapping)
            .map_err(|_| CompileRefused("mapping_invalid"))?;
        let (bronze_ns, bronze_table) = quality::layers::bronze(&mapping);
        // A dataset without silver is read from bronze (decision 0061, point 2).
        let silver = quality::layers::silver(&mapping).map(|(ns, t)| lake(ns, t));
        let columns = source_columns(&self.pool, &mapping)
            .await
            .map_err(|e| match e {
                FactsError::Refused(class) => CompileRefused(class),
                FactsError::Failed(e) => database(e),
            })?;
        let j = Job {
            catalog_commit: Some(&snapshot.commit),
            ..j
        };
        let input = PrepareInput {
            mapping: &mapping,
            bronze: lake(bronze_ns, bronze_table),
            silver,
            source_columns: &columns,
        };
        quality_jobs::prepare(&j, &input).map_err(refused)
    }

    /// A campaign's numbers at a cut already evaluated (decision 0098,
    /// point 8): the campaigns running today, over the cut's current run.
    async fn campaign_progress(
        &self,
        j: Job<'_>,
        job: &JobRequest,
    ) -> Result<Bundle, CompileRefused> {
        // A deleted campaign's rows of gold removed (its job names it).
        if let Some(campaign) = quality::campaigns::progress::forgotten(&self.pool, j.run)
            .await
            .map_err(database)?
        {
            return quality_jobs::forget_campaign(&j, &campaign).map_err(refused);
        }
        let (Some(dataset), Some(cut)) = (j.dataset, job.cut) else {
            return Err(CompileRefused("job_incomplete"));
        };
        let catalog = self
            .catalog
            .as_deref()
            .ok_or(CompileRefused("catalog_not_configured"))?;
        let (commit, mapping, rules, evaluated) =
            quality::job_inputs::progress_facts(&self.pool, catalog, dataset, cut)
                .await
                .map_err(facts)?;
        let campaigns = campaigns::scopes(&self.pool, dataset, &rules, chrono::Utc::now())
            .await
            .map_err(database)?;
        let run_seq = next_run_seq(&self.pool).await.map_err(database)?;
        let j = Job {
            run_seq: Some(run_seq),
            catalog_commit: Some(&commit),
            ..j
        };
        let input = quality_jobs::CampaignProgressInput {
            mapping: &mapping,
            evaluated: &evaluated,
            campaigns: &campaigns,
        };
        quality_jobs::campaign_progress(&j, &input).map_err(refused)
    }

    /// An evaluate from the catalog's `main` now, with a new `run_seq`.
    async fn evaluate(&self, j: Job<'_>, job: &JobRequest) -> Result<Bundle, CompileRefused> {
        let (Some(dataset), Some(cut)) = (j.dataset, job.cut) else {
            return Err(CompileRefused("job_incomplete"));
        };
        let catalog = self
            .catalog
            .as_deref()
            .ok_or(CompileRefused("catalog_not_configured"))?;
        let facts = evaluate_facts(&self.pool, catalog, dataset, cut)
            .await
            .map_err(facts)?;
        self.compile_evaluate(j, facts, AtSnapshots::default())
            .await
    }

    /// A backfill (step 22): an evaluate of a retained cut pinned to its
    /// manifest's rules commit and silver and bronze snapshots.
    async fn backfill(&self, j: Job<'_>, job: &JobRequest) -> Result<Bundle, CompileRefused> {
        let (Some(dataset), Some(cut)) = (j.dataset, job.cut) else {
            return Err(CompileRefused("job_incomplete"));
        };
        let catalog = self
            .catalog
            .as_deref()
            .ok_or(CompileRefused("catalog_not_configured"))?;
        let manifests = self
            .manifests
            .as_deref()
            .ok_or(CompileRefused("lake_not_configured"))?;
        let (f, at) = backfill_facts(&self.pool, catalog, manifests, dataset, cut)
            .await
            .map_err(facts)?;
        let at = AtSnapshots {
            silver: at.silver,
            bronze: at.bronze,
        };
        self.compile_evaluate(j, f, at).await
    }

    async fn compile_evaluate(
        &self,
        j: Job<'_>,
        facts: quality::job_inputs::EvaluateFacts,
        at: AtSnapshots,
    ) -> Result<Bundle, CompileRefused> {
        let (bronze_ns, bronze_table) = quality::layers::bronze(&facts.mapping);
        let silver = quality::layers::silver(&facts.mapping).map(|(ns, t)| lake(ns, t));
        // Without silver the rules read bronze typed through the mapping
        // (decision 0061, point 2), each column by the type bronze has.
        let bronze_types = match silver {
            Some(_) => BTreeMap::new(),
            None => source_columns(&self.pool, &facts.mapping)
                .await
                .map_err(self::facts)?
                .into_iter()
                .map(|(n, t)| (n, quality_rules_trino::bronze_type(&t).0))
                .collect(),
        };
        let run_seq = next_run_seq(&self.pool).await.map_err(database)?;
        let j = Job {
            run_seq: Some(run_seq),
            catalog_commit: Some(&facts.commit),
            ..j
        };
        let previous = facts.previous.map(|d| d.format("%Y-%m-%d").to_string());
        let ref_pieces = facts
            .references
            .iter()
            .map(|r| pieces_of(r.across.as_ref()))
            .collect::<Result<Vec<_>, _>>()?;
        let references: Vec<ReferencePin<'_>> = facts
            .references
            .iter()
            .zip(&ref_pieces)
            .map(|(r, p)| ReferencePin {
                name: &r.name,
                silver: lake(r.namespace.clone(), r.table.clone()),
                load: r.load.as_deref(),
                across: window_of(r.across.as_ref(), p.as_ref()),
            })
            .collect();
        let pieces = pieces_of(facts.across.as_ref())?;
        let campaigns = campaigns::scopes(
            &self.pool,
            &facts.mapping.dataset.value,
            &facts.rules,
            chrono::Utc::now(),
        )
        .await
        .map_err(database)?;
        let input = EvaluateInput {
            mapping: &facts.mapping,
            rules: &facts.rules,
            measures: &facts.measures,
            tables: &facts.tables,
            references: &references,
            silver,
            bronze: lake(bronze_ns, bronze_table),
            load: facts.load.as_deref(),
            across: window_of(facts.across.as_ref(), pieces.as_ref()),
            previous: previous.as_deref(),
            bronze_types: &bronze_types,
            rules_commit: &facts.commit,
            exact_sort_limit: exact_sort_limit(),
            at,
            campaigns: &campaigns,
        };
        quality_jobs::evaluate(&j, &input).map_err(refused)
    }
}

/// An incremental load with no window is a files source's only (every new
/// file whole, decision 0114): a table has no days to read by.
fn windowless_incremental(
    mapping: &quality::mapping::Mapping,
    driver: Option<&str>,
) -> Result<(), CompileRefused> {
    let windowless = mapping.strategy() == quality::mapping::LoadStrategy::Incremental
        && mapping.incremental().is_none();
    if windowless && driver != Some("files") {
        return Err(CompileRefused("incremental_needs_window"));
    }
    Ok(())
}

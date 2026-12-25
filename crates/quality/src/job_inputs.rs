//! What a job's compile reads from the core's database (decision 0090,
//! amendment A1 point 2): the server gathers it and hands it to the pure
//! compiler, `quality-jobs`. Names, numbers and settings only.

use chrono::NaiveDate;
use quality_rules::check::{Compiled, Measure};
use quality_rules::model::RulesFile;
use quality_rules::sql::{Table, Tables};
use quality_rules::tree::parse_expr;
use sqlx::PgPool;

use crate::catalog::Catalog;
use crate::lake::WAREHOUSE;
use crate::manifest::{EvaluateManifest, ManifestStore};
use crate::mapping::{same_name, Mapping};
use crate::rules_compile::{compile_rules, CompiledRules, Uncompiled};

/// The next value of gold's run order: each compile of a gold writer
/// takes one, so a later compile of the same cut wins the flip (point 4).
pub async fn next_run_seq(pool: &PgPool) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar("SELECT nextval('quality.gold_run_seq')")
        .fetch_one(pool)
        .await
}

/// One of a dataset's remediation SLAs as approved now (decision 0059).
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct DatasetSla {
    pub dimension: String,
    pub grp: Option<String>,
    pub days: i32,
}

/// A dataset's SLAs, in a fixed order so two compiles write the same SQL.
pub async fn dataset_slas(pool: &PgPool, dataset: &str) -> Result<Vec<DatasetSla>, sqlx::Error> {
    sqlx::query_as(
        "SELECT dimension, grp, days FROM quality.remediation_slas
         WHERE dataset = $1 ORDER BY dimension, grp NULLS FIRST",
    )
    .bind(dataset)
    .fetch_all(pool)
    .await
}

/// What an evaluate's compile reads besides the job (decision 0090,
/// amendment A1 point 3): the dataset's mapping and rules at the catalog's
/// `main`, the cut's accepted load and the previous cut of the index.
#[derive(Debug, Clone)]
pub struct EvaluateFacts {
    /// The catalog's commit the mapping and rules were read at.
    pub commit: String,
    pub mapping: Mapping,
    pub rules: Vec<Compiled>,
    /// The quality dimensions' measures (decision 0095).
    pub measures: Vec<Measure>,
    /// The tables the rules' references read, by reference name.
    pub tables: Tables,
    /// Each reference's silver and the load of its same cut (ruling 61).
    pub references: Vec<ReferenceFacts>,
    /// The cut's extraction, the load its bronze and silver rows carry.
    pub load: Option<String>,
    /// An incremental cut's window across its loads (decision 0109).
    pub across: Option<AcrossFacts>,
    /// The dataset's latest cut before this one in the index.
    pub previous: Option<NaiveDate>,
}

/// A referenced dataset's silver table and the load of the cut it is
/// read at (`as_of`: the same cut).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReferenceFacts {
    pub name: String,
    pub namespace: String,
    pub table: String,
    pub load: Option<String>,
    /// An incremental reference's window across its loads (decision 0109).
    pub across: Option<AcrossFacts>,
}

/// An incremental dataset's cut, read across the loads that hold its
/// window (decision 0109): the window's field, its source column and each
/// day's load.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcrossFacts {
    /// The window's field and source column; empty for a keyed load
    /// with no window.
    pub field: String,
    pub column: String,
    pub pieces: Vec<crate::load_window::Piece>,
    /// A keyed load's key (`upsert`, `cdc`): its fields and source
    /// columns; each piece then holds a load, read whole by key, and the
    /// window's days.
    pub key_fields: Vec<String>,
    pub key_columns: Vec<String>,
    /// A `cdc` load: rows mark deletions.
    pub deletions: bool,
    /// A files dataset's cut (decision 0114, amended 2026-12-21): its
    /// loaded files, each read by `_file` from its load, whatever dates
    /// their rows carry; `pieces` then empty and no day kept.
    pub files: Option<Vec<quality_files::FileRead>>,
}

/// A files dataset's incremental or `upsert` cut read across its loads by
/// file: every loaded file, each name's newest content; with the
/// mapping's key, each key's rows from the file landed last.
async fn files_across(
    pool: &PgPool,
    mapping: &Mapping,
    dataset: &str,
    cut: NaiveDate,
) -> Result<Option<AcrossFacts>, FactsError> {
    let failed = |e: sqlx::Error| FactsError::Failed(e.to_string());
    let Some(from) = mapping.from.as_ref() else {
        return Ok(None);
    };
    if !crate::files_convert::strategy(mapping).across()
        || !crate::files_api::is_files_source(pool, &from.value.source)
            .await
            .map_err(failed)?
    {
        return Ok(None);
    }
    let reads = crate::files_convert::reads(pool, dataset, cut)
        .await
        .map_err(failed)?;
    let key: Option<Vec<(String, String)>> = mapping
        .key
        .iter()
        .map(|k| Some((k.clone(), mapping.fields.get(k)?.value.column.clone())))
        .collect();
    let (key_fields, key_columns) = key.unwrap_or_default().into_iter().unzip();
    Ok(Some(AcrossFacts {
        field: String::new(),
        column: String::new(),
        pieces: Vec::new(),
        key_fields,
        key_columns,
        deletions: false,
        files: Some(reads),
    }))
}

/// `mapping`'s cut read across its loads, when its load is incremental
/// or keyed (decision 0109); a files dataset's by file.
pub async fn across_of(
    pool: &PgPool,
    mapping: &Mapping,
    dataset: &str,
    cut: NaiveDate,
) -> Result<Option<AcrossFacts>, FactsError> {
    let failed = |e: sqlx::Error| FactsError::Failed(e.to_string());
    if let Some(files) = files_across(pool, mapping, dataset, cut).await? {
        return Ok(Some(files));
    }
    if let Some(keyed) = mapping.keyed() {
        let loaded = crate::load_keyed::loaded(pool, dataset, cut)
            .await
            .map_err(failed)?;
        // The window's days, the same for every load; all days without.
        let window = mapping
            .from
            .as_ref()
            .and_then(|f| f.value.window.as_ref())
            .and_then(|w| Some((w, mapping.fields.get(&w.field)?)));
        let (field, column, first) = match window {
            Some((w, f)) => (
                w.field.clone(),
                f.value.column.clone(),
                cut.checked_sub_days(chrono::Days::new(w.days.into()))
                    .unwrap_or(NaiveDate::MIN),
            ),
            // No window: the days are not read (no column); the cut keeps
            // them a date Trino can write.
            None => (String::new(), String::new(), cut),
        };
        let pieces = crate::load_keyed::chain(&loaded)
            .iter()
            .map(|l| crate::load_window::Piece {
                cut: l.cut,
                load: l.load.clone(),
                first,
                until: cut,
            })
            .collect();
        return Ok(Some(AcrossFacts {
            field,
            column,
            pieces,
            key_fields: keyed.key.iter().map(|(f, _)| (*f).to_owned()).collect(),
            key_columns: keyed.key.iter().map(|(_, c)| (*c).to_owned()).collect(),
            deletions: keyed.strategy == crate::mapping::LoadStrategy::Cdc,
            files: None,
        }));
    }
    let Some(inc) = mapping.incremental() else {
        return Ok(None);
    };
    let loaded = crate::load_window::loaded(pool, dataset, cut, inc.days)
        .await
        .map_err(failed)?;
    Ok(Some(AcrossFacts {
        field: inc.field.to_owned(),
        column: inc.column.to_owned(),
        pieces: crate::load_window::pieces(cut, inc.days, &loaded),
        key_fields: Vec::new(),
        key_columns: Vec::new(),
        deletions: false,
        files: None,
    }))
}

/// A referenced dataset's cut read across its loads, when its mapping
/// (among the catalog's others) loads incrementally.
pub(crate) async fn reference_across(
    pool: &PgPool,
    others: &[crate::catalog::DatasetMapping],
    dataset: &str,
    cut: NaiveDate,
) -> Result<Option<AcrossFacts>, FactsError> {
    let Some(mapping) = others
        .iter()
        .find(|o| o.dataset == dataset)
        .and_then(|o| Mapping::parse(&o.yaml).ok())
    else {
        return Ok(None);
    };
    across_of(pool, &mapping, dataset, cut).await
}

/// Why an evaluate's facts could not be gathered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FactsError {
    /// A class the job runner is told: the job cannot be compiled as it is.
    Refused(&'static str),
    /// The database or the catalog failed.
    Failed(String),
}

/// `dataset`'s facts for an evaluate of `cut`. A rules file that does not
/// compile against the mapping refuses the job, and so does a reference
/// to a dataset with no mapping, no silver or no such cut, or a reference
/// name two files give different datasets.
pub async fn evaluate_facts(
    pool: &PgPool,
    catalog: &dyn Catalog,
    dataset: &str,
    cut: NaiveDate,
) -> Result<EvaluateFacts, FactsError> {
    let snapshot = catalog
        .snapshot(dataset)
        .await
        .map_err(FactsError::Failed)?
        .ok_or(FactsError::Refused("no_mapping"))?;
    facts_of(pool, snapshot, dataset, cut).await
}

/// What a `campaign_progress` job reads (decision 0098, point 8): the
/// dataset's mapping and compiled rules on `main` now, the commit they
/// were read at, and the cut's current (evaluated) run: the one its index
/// was taken from. Refused when the cut has none.
pub async fn progress_facts(
    pool: &PgPool,
    catalog: &dyn Catalog,
    dataset: &str,
    cut: NaiveDate,
) -> Result<(String, Mapping, Vec<Compiled>, String), FactsError> {
    let evaluated: Option<String> = sqlx::query_scalar(
        "SELECT job_id::text FROM quality.run_summary WHERE dataset = $1 AND cut = $2",
    )
    .bind(dataset)
    .bind(cut)
    .fetch_optional(pool)
    .await
    .map_err(|e| FactsError::Failed(e.to_string()))?;
    let evaluated = evaluated.ok_or(FactsError::Refused("cut_not_evaluated"))?;
    let snapshot = catalog
        .snapshot(dataset)
        .await
        .map_err(FactsError::Failed)?
        .ok_or(FactsError::Refused("no_mapping"))?;
    // With its link to the owners' dashboard (decision 0112, ruling 10).
    let mapping = crate::owners_dashboard::mapping_of(&snapshot)
        .map_err(|_| FactsError::Refused("mapping_invalid"))?;
    let files = snapshot
        .rules
        .iter()
        .map(|r| (r.file.as_str(), r.yaml.as_str()));
    let compiled = compile_rules(&mapping.schema(), files, Some(&snapshot.others))
        .map_err(|e| refused_rules(dataset, &e))?;
    Ok((snapshot.commit, mapping, compiled.rules, evaluated))
}

/// A retained cut's facts for its backfill (decision 0090, step 22, point
/// 11.3): the mapping and rules at the commit its manifest names, and the
/// silver and bronze snapshots the manifest recorded.
pub async fn backfill_facts(
    pool: &PgPool,
    catalog: &dyn Catalog,
    manifests: &dyn ManifestStore,
    dataset: &str,
    cut: NaiveDate,
) -> Result<(EvaluateFacts, RecordedSnapshots), FactsError> {
    let key: Option<Option<String>> = sqlx::query_scalar(
        "SELECT manifest FROM quality.run_summary WHERE dataset = $1 AND cut = $2",
    )
    .bind(dataset)
    .bind(cut)
    .fetch_optional(pool)
    .await
    .map_err(|e| FactsError::Failed(e.to_string()))?;
    let key = key.flatten().ok_or(FactsError::Refused("no_manifest"))?;
    let body = manifests
        .get(WAREHOUSE, &key)
        .await
        .map_err(FactsError::Failed)?
        .ok_or(FactsError::Refused("no_manifest"))?;
    let manifest: EvaluateManifest =
        serde_json::from_slice(&body).map_err(|_| FactsError::Refused("manifest_invalid"))?;
    let snapshot = catalog
        .snapshot_at(dataset, &manifest.catalog_commit)
        .await
        .map_err(FactsError::Failed)?
        .ok_or(FactsError::Refused("no_mapping"))?;
    let recorded = RecordedSnapshots::of(&manifest, dataset);
    Ok((facts_of(pool, snapshot, dataset, cut).await?, recorded))
}

/// The snapshots a manifest recorded of the dataset's silver and bronze.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RecordedSnapshots {
    pub silver: Option<i64>,
    pub bronze: Option<i64>,
}

impl RecordedSnapshots {
    fn of(m: &EvaluateManifest, dataset: &str) -> Self {
        let at = |silver: bool| {
            m.snapshots
                .iter()
                .find(|s| s.dataset == dataset && (s.layer.as_deref() == Some("silver")) == silver)
                .and_then(|s| s.snapshot.parse().ok())
        };
        Self {
            silver: at(true),
            bronze: at(false),
        }
    }
}

async fn facts_of(
    pool: &PgPool,
    snapshot: crate::catalog::CatalogSnapshot,
    dataset: &str,
    cut: NaiveDate,
) -> Result<EvaluateFacts, FactsError> {
    // With its link to the owners' dashboard (decision 0112, ruling 10).
    let mapping = crate::owners_dashboard::mapping_of(&snapshot)
        .map_err(|_| FactsError::Refused("mapping_invalid"))?;
    let files = snapshot
        .rules
        .iter()
        .map(|r| (r.file.as_str(), r.yaml.as_str()));
    let CompiledRules {
        rules,
        measures,
        tables,
        referenced,
    } = compile_rules(&mapping.schema(), files, Some(&snapshot.others))
        .map_err(|e| refused_rules(dataset, &e))?;
    let failed = |e: sqlx::Error| FactsError::Failed(e.to_string());
    let load = cut_load(pool, dataset, cut).await?;
    let mut pins = Vec::new();
    for (name, (ns, table, other)) in referenced {
        let ready = match reference_ready(pool, &other, cut).await {
            Ok(()) => cut_load(pool, &other, cut)
                .await?
                .ok_or(FactsError::Refused("reference_cut_missing")),
            Err(e) => Err(e),
        };
        let load = match ready {
            Ok(load) => load,
            Err(FactsError::Refused(class)) => {
                note_reference_refusal(pool, dataset, cut, class, &other).await;
                return Err(FactsError::Refused(class));
            }
            Err(e) => return Err(e),
        };
        let across = reference_across(pool, &snapshot.others, &other, cut).await?;
        pins.push(ReferenceFacts {
            name,
            namespace: ns,
            table,
            load,
            across,
        });
    }
    let across = across_of(pool, &mapping, dataset, cut).await?;
    let previous: Option<NaiveDate> = sqlx::query_scalar(
        "SELECT max(cut) FROM quality.run_summary WHERE dataset = $1 AND cut < $2",
    )
    .bind(dataset)
    .bind(cut)
    .fetch_one(pool)
    .await
    .map_err(failed)?;
    Ok(EvaluateFacts {
        commit: snapshot.commit,
        mapping,
        rules,
        measures,
        tables,
        references: pins,
        load: load.flatten(),
        across,
        previous,
    })
}

/// Whether the dataset's approved rules at `snapshot` check an e-mail
/// domain (`domain_resolves`, decision 0097): its cut chain then runs a
/// `domains` job before the evaluate. Rules that do not compile check
/// none here; the evaluate refuses them.
pub fn checks_domains(snapshot: &crate::catalog::CatalogSnapshot) -> bool {
    let Ok(mapping) = Mapping::parse(&snapshot.mapping) else {
        return false;
    };
    let files = snapshot
        .rules
        .iter()
        .map(|r| (r.file.as_str(), r.yaml.as_str()));
    compile_rules(&mapping.schema(), files, Some(&snapshot.others)).is_ok_and(|c| {
        c.rules
            .iter()
            .any(|r| r.pattern == quality_rules::model::Pattern::DomainResolves)
    })
}

/// Rules that do not compile refuse the job: a reference's own class
/// (`reference_has_no_mapping`, …) as it is, any other `rules_invalid`;
/// the file, rule and reason are logged (names only).
pub(crate) fn refused_rules(dataset: &str, e: &Uncompiled) -> FactsError {
    tracing::warn!(dataset, cause = e.describe(), "the rules do not compile");
    FactsError::Refused(if e.reason.starts_with("reference_") {
        e.reason
    } else {
        "rules_invalid"
    })
}

/// The accepted load of the cut `c` (`quality.cuts c`), as SQL: its last
/// extraction run a job runner reported done (decision 0090, point 5.2 and
/// ruling 67: the load is the run's id), else the core's own extraction
/// job, for loads written before runs reported.
pub(crate) const ACCEPTED_LOAD: &str = "coalesce((
    SELECT b.run FROM quality.job_bundles b
      JOIN quality.job_reports r ON r.run = b.run
     WHERE b.kind = 'extract' AND r.state = 'done'
       AND b.dataset = c.dataset AND b.cut = c.cut
     ORDER BY r.received_at DESC, b.run DESC LIMIT 1), c.extract_job::text)";

/// The cut's row: `None` if it has none, else its accepted load (if any).
pub async fn cut_load(
    pool: &PgPool,
    dataset: &str,
    cut: NaiveDate,
) -> Result<Option<Option<String>>, FactsError> {
    let sql =
        format!("SELECT {ACCEPTED_LOAD} FROM quality.cuts c WHERE c.dataset = $1 AND c.cut = $2");
    sqlx::query_scalar(&sql)
        .bind(dataset)
        .bind(cut)
        .fetch_optional(pool)
        .await
        .map_err(|e| FactsError::Failed(e.to_string()))
}

/// The cut's accepted load, which its `derive` reads from bronze: `None`
/// when the cut has none yet.
pub async fn accepted_load(
    pool: &PgPool,
    dataset: &str,
    cut: NaiveDate,
) -> Result<Option<String>, FactsError> {
    Ok(cut_load(pool, dataset, cut).await?.flatten())
}

/// Whether a reference's cut of the same day has its silver: a cut that
/// is done or whose derive a runner reported done. One still running
/// refuses the job as `reference_cut_running`, one that failed as
/// `reference_cut_failed`, none as `reference_cut_missing`. Read before it,
/// the reference pinned a load not in its silver: no rows, or no table at
/// all on its dataset's first cut. A cut opened by hand waits for it
/// before its chain starts (`chain_starts`).
async fn reference_ready(pool: &PgPool, dataset: &str, cut: NaiveDate) -> Result<(), FactsError> {
    let state: Option<(String, bool)> = sqlx::query_as(
        "SELECT c.state, EXISTS (
                SELECT 1 FROM quality.job_bundles b
                  JOIN quality.job_reports r ON r.run = b.run
                 WHERE b.kind = 'derive' AND r.state = 'done'
                   AND b.dataset = c.dataset AND b.cut = c.cut)
           FROM quality.cuts c WHERE c.dataset = $1 AND c.cut = $2",
    )
    .bind(dataset)
    .bind(cut)
    .fetch_optional(pool)
    .await
    .map_err(|e| FactsError::Failed(e.to_string()))?;
    match state {
        None => Err(FactsError::Refused("reference_cut_missing")),
        Some((state, derived)) if state == "done" || derived => Ok(()),
        Some((state, _)) if state == "failed" => Err(FactsError::Refused("reference_cut_failed")),
        Some(_) => Err(FactsError::Refused("reference_cut_running")),
    }
}

/// Keeps which referenced dataset refused `dataset`'s cut of `cut`
/// (`quality.reference_refusals`), so the failed cut names it. Best
/// effort: a failure to keep it is logged, the refusal stands.
async fn note_reference_refusal(
    pool: &PgPool,
    dataset: &str,
    cut: NaiveDate,
    class: &'static str,
    reference: &str,
) {
    tracing::info!(dataset, %cut, reference, error = class, "a referenced dataset's cut is not ready");
    let kept = sqlx::query(
        "INSERT INTO quality.reference_refusals (dataset, cut, class, reference)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT (dataset, cut) DO UPDATE
            SET class = EXCLUDED.class, reference = EXCLUDED.reference, refused_at = now()",
    )
    .bind(dataset)
    .bind(cut)
    .bind(class)
    .bind(reference)
    .execute(pool)
    .await;
    if let Err(e) = kept {
        tracing::warn!(dataset, "keeping a reference's refusal: {e}");
    }
}

/// Whether a listing of the catalog `key` is queued or running.
pub async fn listing_under_way(pool: &PgPool, key: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM quality.jobs
          WHERE kind = $1 AND parameters->>'source' = $2 AND state IN ('queued', 'running'))",
    )
    .bind(crate::source_tables::KIND)
    .bind(key)
    .fetch_one(pool)
    .await
}

/// A reference's silver namespace and table, and its dataset, by name.
pub type Referenced = std::collections::BTreeMap<String, (String, String, String)>;

/// The file's references as tables: the referenced dataset's silver in
/// the lake catalog, its `where` as the filter.
pub fn references(
    file: &RulesFile,
    others: &[crate::catalog::DatasetMapping],
    tables: &mut Tables,
    referenced: &mut Referenced,
) -> Result<(), FactsError> {
    for (name, r) in &file.references {
        let dataset = &r.dataset.value;
        let yaml = others
            .iter()
            .find(|o| &o.dataset == dataset)
            .ok_or(FactsError::Refused("reference_has_no_mapping"))?;
        let other = Mapping::parse(&yaml.yaml)
            .map_err(|_| FactsError::Refused("reference_has_no_mapping"))?;
        let (ns, table) =
            crate::layers::silver(&other).ok_or(FactsError::Refused("reference_has_no_silver"))?;
        let filter = match &r.filter {
            Some(w) => {
                Some(parse_expr(&w.value).map_err(|_| FactsError::Refused("rules_invalid"))?)
            }
            None => None,
        };
        let t = Table {
            path: vec!["lake".into(), ns.clone(), table.clone()],
            filter,
            pinned: None,
        };
        match tables.get(name) {
            Some(known) if known != &t => {
                return Err(FactsError::Refused("reference_name_clash"));
            }
            _ => {
                tables.insert(name.clone(), t);
                referenced.insert(name.clone(), (ns, table, dataset.clone()));
            }
        }
    }
    Ok(())
}

/// The mapped table's columns and their types as the source's latest
/// listing gives them (decision 0090, ruling 68), for a prepare or an
/// extract. A mapping with no `from`, a source never listed, or a table
/// not in its listing refuses the job.
pub async fn source_columns(
    pool: &PgPool,
    mapping: &Mapping,
) -> Result<Vec<(String, String)>, FactsError> {
    let from = mapping
        .from
        .as_ref()
        .ok_or(FactsError::Refused("mapping_has_no_source"))?;
    // A full name's database is read by its own catalog (decision 0108):
    // the source's, or another database's once opened or mapped.
    let key = crate::source_catalog::key_of(pool, &from.value.source, from.value.database(), false)
        .await
        .map_err(|e| FactsError::Failed(e.to_string()))?
        .ok_or(FactsError::Refused("source_database_not_listed"))?;
    let (schema, table) = from.value.schema_and_table();
    let tables: Option<sqlx::types::Json<Vec<crate::source_tables::SourceTable>>> =
        sqlx::query_scalar(
            "SELECT tables FROM quality.source_tables WHERE source = $1
         UNION ALL
         SELECT tables FROM quality.catalog_tables WHERE key = $1
         LIMIT 1",
        )
        .bind(&key)
        .fetch_optional(pool)
        .await
        .map_err(|e| FactsError::Failed(e.to_string()))?;
    // A listing under way (the source was just saved, or its database
    // opened): the cut would read the listing before it. A cut opened by
    // hand waits for it before its chain starts (`chain_starts`).
    if listing_under_way(pool, &key)
        .await
        .map_err(|e| FactsError::Failed(e.to_string()))?
    {
        return Err(FactsError::Refused("source_listing"));
    }
    let tables = tables.ok_or(FactsError::Refused("source_not_listed"))?.0;
    let found = tables
        .into_iter()
        .find(|t| same_name(table, &t.name) && schema.is_none_or(|s| same_name(s, &t.schema)))
        .ok_or(FactsError::Refused("source_table_not_listed"))?;
    let listed: Vec<(String, String)> = found
        .columns
        .into_iter()
        .map(|c| (c.name, c.data_type))
        .collect();
    // A column a field reads that the source no longer lists: the cut
    // fails, naming it in the log, rather than load the field empty (the
    // user's ruling of 2026-12-07).
    let gone = gone_columns(mapping, &listed);
    if !gone.is_empty() {
        tracing::warn!(
            dataset = %mapping.dataset.value,
            columns = %gone.join(", "),
            "the source no longer lists columns the mapping reads: restore them or take their fields out"
        );
        return Err(FactsError::Refused("source_column_gone"));
    }
    Ok(listed)
}

/// The columns `mapping`'s fields read that `listed` does not have, in
/// the mapping's order.
#[must_use]
pub fn gone_columns(mapping: &Mapping, listed: &[(String, String)]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for f in mapping.fields.values() {
        let c = &f.value.column;
        if !listed.iter().any(|(n, _)| same_name(c, n)) && !out.iter().any(|o| same_name(o, c)) {
            out.push(c.clone());
        }
    }
    out
}

/// Bronze's columns and types as `dataset`'s latest done extract read them
/// back (its `bronze_columns` statement): none before its first extract.
/// Bronze keeps the types it was made with; a source column whose type
/// changed since is read as bronze's (the user's ruling of 2026-12-06).
pub async fn bronze_columns(
    pool: &PgPool,
    dataset: &str,
) -> Result<Vec<(String, String)>, FactsError> {
    let report: Option<serde_json::Value> = sqlx::query_scalar(
        "SELECT r.report FROM quality.job_bundles b
           JOIN quality.job_reports r ON r.run = b.run
          WHERE b.kind = 'extract' AND r.state = 'done' AND b.dataset = $1
          ORDER BY r.received_at DESC, b.run DESC LIMIT 1",
    )
    .bind(dataset)
    .fetch_optional(pool)
    .await
    .map_err(|e| FactsError::Failed(e.to_string()))?;
    Ok(report.as_ref().map(bronze_of_report).unwrap_or_default())
}

/// The statement of a `derive` that reads silver's columns back.
pub const SILVER_COLUMNS: &str = "silver_columns";

/// Silver's columns and types as `dataset`'s latest done derive read them
/// back (its [`SILVER_COLUMNS`] statement): none before its first derive,
/// or from a derive older than that statement. Silver keeps a column a
/// field no longer writes, which only this names.
pub async fn silver_columns(
    pool: &PgPool,
    dataset: &str,
) -> Result<Vec<(String, String)>, FactsError> {
    let report: Option<serde_json::Value> = sqlx::query_scalar(
        "SELECT r.report FROM quality.job_bundles b
           JOIN quality.job_reports r ON r.run = b.run
          WHERE b.kind = 'derive' AND r.state = 'done' AND b.dataset = $1
          ORDER BY r.received_at DESC, b.run DESC LIMIT 1",
    )
    .bind(dataset)
    .fetch_optional(pool)
    .await
    .map_err(|e| FactsError::Failed(e.to_string()))?;
    Ok(report
        .as_ref()
        .map(|r| columns_of_report(r, SILVER_COLUMNS))
        .unwrap_or_default())
}

/// The `bronze_columns` rows of an extract's report: `[name, type]` each.
pub fn bronze_of_report(report: &serde_json::Value) -> Vec<(String, String)> {
    columns_of_report(report, "bronze_columns")
}

/// The rows of a report's statement `id`: `[name, type]` each.
fn columns_of_report(report: &serde_json::Value, id: &str) -> Vec<(String, String)> {
    report["statements"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| s["id"] == id)
        .flat_map(|s| s["rows"].as_array().cloned().unwrap_or_default())
        .filter_map(|row| {
            Some((
                row.get(0)?.as_str()?.to_owned(),
                row.get(1)?.as_str()?.to_owned(),
            ))
        })
        .collect()
}

/// The listed `columns` with the type bronze has for each it has (names
/// compared as the mapping compares them), so the extract casts to it and
/// derive reads it; a column bronze does not have keeps its listed type.
pub fn as_in_bronze(
    columns: Vec<(String, String)>,
    bronze: &[(String, String)],
) -> Vec<(String, String)> {
    columns
        .into_iter()
        .map(|(name, listed)| {
            let ty = bronze
                .iter()
                .find(|(b, _)| same_name(b, &name))
                .map_or(listed, |(_, t)| t.clone());
            (name, ty)
        })
        .collect()
}

#[cfg(test)]
mod bronze_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn bronze_s_types_are_read_from_its_statement_in_the_report() {
        let report = json!({ "statements": [
            { "id": "load", "state": "done" },
            { "id": "bronze_columns", "state": "done",
              "rows": [["zonaasesor", "integer"], ["nombre", "varchar"], ["bad"]] },
        ]});
        assert_eq!(
            bronze_of_report(&report),
            [
                ("zonaasesor".to_owned(), "integer".to_owned()),
                ("nombre".to_owned(), "varchar".to_owned())
            ]
        );
        assert!(bronze_of_report(&json!({})).is_empty());
    }

    #[test]
    fn a_listed_column_takes_bronze_s_type_and_a_new_one_keeps_its_own() {
        let listed = vec![
            ("ZonaAsesor".to_owned(), "varchar(10)".to_owned()),
            ("Nueva".to_owned(), "date".to_owned()),
        ];
        let bronze = [("zonaasesor".to_owned(), "integer".to_owned())];
        assert_eq!(
            as_in_bronze(listed, &bronze),
            [
                ("ZonaAsesor".to_owned(), "integer".to_owned()),
                ("Nueva".to_owned(), "date".to_owned())
            ]
        );
    }
}

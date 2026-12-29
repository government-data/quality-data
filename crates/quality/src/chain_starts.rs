//! The jobs a person asks for, handed to the orchestrator (decision 0090,
//! rulings 92(a), 100 and 103): each `catalog`, `records`, `map`, `tables`,
//! `test_rule`, console (`query`) or `slas` job queued within its hour
//! starts one chain of one step (a `tables` listing after its source's `catalog`
//! setup, [`crate::source_catalog`]), and a cut a person opened (_Run now_, or a map's
//! first cut: one with no schedule) starts its chain of prepare, extract,
//! derive and evaluate as a schedule's fire does (ruling 120), through the
//! [`Chains`] port (the server calls the
//! orchestrator's `POST …/internal/chains` with the core's machine
//! certificate and its own machine token). A job is handed over once: the
//! chain the orchestrator answered is kept; a failed call is tried again
//! on the next round.

use async_trait::async_trait;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::catalog::Catalog;
use crate::mapping::Mapping;
use crate::schedules_api::{before_extract, cut_steps, Step};

/// The kinds a person asks for that run on Trino as a chain of their own.
pub const ON_DEMAND: &[&str] = &[
    "catalog",
    "install",
    "records",
    "map",
    "tables",
    "test_rule",
    "query",
    "entity_key",
    // A dataset's SLAs saved (decision 0089, point 2.2).
    crate::sla_api::JOB_KIND,
    // A campaign's numbers at a cut already evaluated (decision 0098).
    crate::campaigns::progress::JOB_KIND,
    // A dataset's own dashboard row in gold (decision 0111, point 5).
    crate::map_form::dashboard::JOB_KIND,
    // A dataset deleted for good: its gold rows removed (decision 0113).
    crate::dataset_delete::RETRACT,
];

/// The on-demand kinds handed over one per dataset at a time: a job waits
/// while another of its kind and dataset was handed over within the hour
/// and is not done or failed (two runs replacing one row of gold at once
/// may leave the older value).
pub const ONE_PER_DATASET: &[&str] = &[crate::map_form::dashboard::JOB_KIND];

/// The on-demand kinds handed over one per source at a time (its
/// `source` parameter): a source's listing remakes its catalog first, and
/// two at once (two layouts saved in a row, a source saved twice) dropped
/// the catalog under the other's statements (`CATALOG_NOT_FOUND`). The
/// later one waits, then makes the catalog as saved by then.
pub const ONE_PER_SOURCE: &[&str] = &[crate::source_tables::KIND, crate::source_catalog::KIND];

/// The on-demand kinds that read their source's last listing when their
/// bundle compiles (the table and its columns): handed over only once no
/// listing of their source (its `source` parameter, the catalog's key) is
/// queued or running. A map asked right after a files layout was saved
/// compiled while the listing that layout started had not run yet, and
/// failed `table_not_listed` (2026-12-24).
pub const AFTER_LISTING: &[&str] = &[crate::map_run::KIND, "records"];

/// The most jobs handed over in one round.
const ROUND: i64 = 50;

/// The orchestrator's task a chain runs in, and its labels (decision
/// 0118, [`crate::orchestrator_flows`]).
#[derive(Debug, Clone, PartialEq)]
pub struct ChainTask {
    pub key: String,
    pub labels: serde_json::Map<String, Value>,
}

/// How long a job naming a dataset or source the orchestrator does not
/// have a task for yet waits for the next declaration, in seconds; then it
/// runs in the platform's «otros trabajos».
const WAITS_FOR_TASK_SECS: i32 = 90;

/// The port to the orchestrator.
#[async_trait]
pub trait Chains: Send + Sync {
    /// Starts `job`'s chain of `steps`, in `task` when the orchestrator
    /// keeps quality's tasks; the orchestrator's chain id.
    async fn start(
        &self,
        job: Uuid,
        steps: &[Step],
        task: Option<&ChainTask>,
    ) -> Result<String, String>;
}

/// Where a job's chain runs: `Ok(None)` on the old flow (no topology
/// taken), `Err(())` when it waits for the next declaration.
fn task_of(
    routed: impl FnOnce(&crate::orchestrator_flows::Topology) -> crate::orchestrator_flows::Routed,
    labels: serde_json::Map<String, Value>,
    may_wait: bool,
) -> Result<Option<ChainTask>, ()> {
    use crate::orchestrator_flows::{current, Routed};
    let Some(topology) = current() else {
        return Ok(None);
    };
    let key = match routed(&topology) {
        Routed::Task(key) => key,
        Routed::Unknown if may_wait => {
            crate::orchestrator_flows::ask_redeclare();
            return Err(());
        }
        Routed::Unknown => "platform:other".to_string(),
    };
    Ok(Some(ChainTask { key, labels }))
}

/// A job's one step: its kind, and what its bundle is asked with (its
/// dataset, cut and source, as the job names them).
pub fn step_of(kind: &str, dataset: Option<&str>, parameters: &Value) -> Step {
    let mut p = json!({});
    if let Some(d) = dataset {
        p["dataset"] = json!(d);
    }
    for key in ["cut", "source"] {
        if let Some(v) = parameters.get(key).and_then(Value::as_str) {
            p[key] = json!(v);
        }
    }
    Step {
        kind: kind.to_owned(),
        parameters: p,
        setup: None,
        engine: None,
    }
}

/// Hands every on-demand job and every cut a person opened not handed over
/// yet to the orchestrator; how many it started. A cut's chain needs its
/// mapping's fingerprint from `catalog`: without it, it waits.
pub async fn hand_over(
    pool: &PgPool,
    chains: &dyn Chains,
    catalog: Option<&dyn Catalog>,
) -> Result<u32, sqlx::Error> {
    let mut started = on_demand(pool, chains).await?;
    if let Some(catalog) = catalog {
        started += opened_cuts(pool, chains, catalog).await?;
    }
    Ok(started)
}

async fn on_demand(pool: &PgPool, chains: &dyn Chains) -> Result<u32, sqlx::Error> {
    let kinds: Vec<String> = ON_DEMAND.iter().map(|k| (*k).to_owned()).collect();
    let serial: Vec<String> = ONE_PER_DATASET.iter().map(|k| (*k).to_owned()).collect();
    let per_source: Vec<String> = ONE_PER_SOURCE.iter().map(|k| (*k).to_owned()).collect();
    let after_listing: Vec<String> = AFTER_LISTING.iter().map(|k| (*k).to_owned()).collect();
    let jobs: Vec<(Uuid, String, Option<String>, Value, bool)> = sqlx::query_as(
        "SELECT j.id, j.kind, j.dataset, j.parameters,
                j.created_at > now() - make_interval(secs => $7) FROM quality.jobs j
          WHERE j.kind = ANY($1) AND j.state = 'queued'
            AND j.created_at > now() - interval '1 hour'
            AND NOT EXISTS (SELECT 1 FROM quality.chain_starts c WHERE c.job = j.id)
            AND NOT (j.kind = ANY($3) AND EXISTS (
                SELECT 1 FROM quality.jobs o JOIN quality.chain_starts c ON c.job = o.id
                 WHERE o.kind = j.kind AND o.dataset = j.dataset AND o.id <> j.id
                   AND o.state IN ('queued', 'running')
                   AND o.created_at > now() - interval '1 hour'))
            AND NOT (j.kind = ANY($4) AND EXISTS (
                SELECT 1 FROM quality.jobs o JOIN quality.chain_starts c ON c.job = o.id
                 WHERE o.kind = ANY($4) AND o.id <> j.id
                   AND o.parameters->>'source' = j.parameters->>'source'
                   AND o.state IN ('queued', 'running')
                   AND o.created_at > now() - interval '1 hour'))
            AND NOT (j.kind = ANY($5) AND EXISTS (
                SELECT 1 FROM quality.jobs o
                 WHERE o.kind = $6 AND o.id <> j.id
                   AND o.parameters->>'source' = j.parameters->>'source'
                   AND o.state IN ('queued', 'running')
                   AND o.created_at > now() - interval '1 hour'))
          ORDER BY j.created_at LIMIT $2",
    )
    .bind(&kinds)
    .bind(ROUND)
    .bind(&serial)
    .bind(&per_source)
    .bind(&after_listing)
    .bind(crate::source_tables::KIND)
    .bind(f64::from(WAITS_FOR_TASK_SECS))
    .fetch_all(pool)
    .await?;
    let mut started = 0;
    // One per dataset in this round too: the oldest goes first.
    let mut handed: std::collections::HashSet<(String, String)> = std::collections::HashSet::new();
    let mut sources: std::collections::HashSet<String> = std::collections::HashSet::new();
    for (id, kind, dataset, parameters, young) in jobs {
        if let (true, Some(d)) = (ONE_PER_DATASET.contains(&kind.as_str()), dataset.as_ref()) {
            if !handed.insert((kind.clone(), d.clone())) {
                continue;
            }
        }
        let source = parameters.get("source").and_then(Value::as_str);
        if let (true, Some(s)) = (ONE_PER_SOURCE.contains(&kind.as_str()), source) {
            if !sources.insert(s.to_owned()) {
                continue;
            }
        }
        let mut steps = Vec::with_capacity(2);
        if let Some(setup) = catalog_first(pool, &kind, &parameters).await? {
            steps.push(setup);
        }
        steps.push(step_of(&kind, dataset.as_deref(), &parameters));
        let labels = crate::orchestrator_flows::labels(&kind, dataset.as_deref(), &parameters);
        let Ok(task) = task_of(
            |t| t.task_for_job(&kind, dataset.as_deref(), &parameters),
            labels,
            young,
        ) else {
            continue;
        };
        started += u32::from(keep(pool, chains, id, &kind, &steps, task.as_ref()).await?);
    }
    Ok(started)
}

/// A source's listing runs after its catalog is made as saved (the
/// ruling of 2026-12-01 on gap A): the `catalog` setup step, which the
/// orchestrator skips while the catalog is the one it last made.
async fn catalog_first(
    pool: &PgPool,
    kind: &str,
    parameters: &Value,
) -> Result<Option<Step>, sqlx::Error> {
    let source = parameters.get("source").and_then(Value::as_str);
    let (crate::source_tables::KIND, Some(source)) = (kind, source) else {
        return Ok(None);
    };
    Ok(crate::source_catalog::wanted(pool, source)
        .await?
        .map(|w| crate::source_catalog::setup_step(source, &w.fingerprint)))
}

/// A cut a person opened reads its source as saved now: its chain starts
/// with the `catalog` setup of the catalog its mapping reads (the source's,
/// or another database's), which the orchestrator skips while that catalog
/// is the one it last made. Without it, a cut run right after its source
/// was changed read the old server, as the listing that remakes the catalog
/// ran beside it.
async fn catalog_of_cut(pool: &PgPool, mapping: &Mapping) -> Result<Option<Step>, sqlx::Error> {
    let Some(from) = mapping.from.as_ref() else {
        return Ok(None);
    };
    let source = &from.value.source;
    let Some(key) =
        crate::source_catalog::key_of(pool, source, from.value.database(), false).await?
    else {
        return Ok(None);
    };
    Ok(crate::source_catalog::wanted(pool, &key)
        .await?
        .map(|w| crate::source_catalog::setup_step(&key, &w.fingerprint)))
}

/// What a cut a person opened waits for before its chain starts, if
/// anything: gold not installed yet (a fresh install whose lake is still
/// joining), gold not installed yet for the layers bucket its mapping names
/// (the bucket was just marked: the minute's install makes its catalogs;
/// only while the cut is `fresh`, [`BUCKET_WAIT_MINUTES`], after which its
/// prepare refuses `bucket_not_layers` as before), its catalog's listing
/// under way (the source was just saved:
/// its prepare would read the listing before it), or the day's cut of a
/// dataset its rules read ([`crate::cut_order`]). Asked again on every
/// round, up to [`crate::cut_order::LONGEST_WAIT_HOURS`]: then the chain
/// starts anyway, and its prepare or evaluate says why if it is still not
/// ready.
async fn waits_for(
    pool: &PgPool,
    catalog: &dyn Catalog,
    dataset: &str,
    mapping: &Mapping,
    snapshot: &crate::catalog::CatalogSnapshot,
    cut: &str,
    fresh: bool,
) -> Result<Option<Waits>, sqlx::Error> {
    if !crate::gold_install::installed(pool).await? {
        return Ok(Some(Waits("waits_for_gold", None)));
    }
    if fresh && crate::dataset_buckets::awaits_install(pool, mapping).await? {
        return Ok(Some(Waits("waits_for_gold", mapping.bucket.clone())));
    }
    if let Some(from) = mapping.from.as_ref() {
        let key =
            crate::source_catalog::key_of(pool, &from.value.source, from.value.database(), false)
                .await?;
        if let Some(key) = key {
            if crate::job_inputs::listing_under_way(pool, &key).await? {
                return Ok(Some(Waits("waits_for_listing", Some(key))));
            }
        }
    }
    let Ok(day) = cut.parse() else {
        return Ok(None);
    };
    Ok(
        crate::cut_order::waits_for(pool, catalog, dataset, snapshot, day)
            .await?
            .map(|other| Waits("waits_for_reference", Some(other))),
    )
}

/// How long a cut a person opened waits for gold's install to make the
/// catalogs of the layers bucket its mapping names (the bucket marked just
/// before): the minute's install, done in a couple of minutes.
const BUCKET_WAIT_MINUTES: i32 = 15;

/// How long after its extraction was queued a cut a person opened may wait
/// for `why`: gold's install for a bucket just marked (`of` names it) only
/// [`BUCKET_WAIT_MINUTES`], anything else
/// [`crate::cut_order::LONGEST_WAIT_HOURS`].
fn wait_limit(why: &str, of: Option<&str>) -> chrono::Duration {
    if why == "waits_for_gold" && of.is_some() {
        chrono::Duration::minutes(i64::from(BUCKET_WAIT_MINUTES))
    } else {
        chrono::Duration::hours(crate::cut_order::LONGEST_WAIT_HOURS)
    }
}

/// What a cut waits for: the reason's code (as its notification names it,
/// [`crate::notices::cut`]) and what it names (a catalog, a dataset).
struct Waits(&'static str, Option<String>);

/// An opened cut's row: its extraction job, dataset, day, whether it may
/// still wait, is young, is fresh, and when its extraction was queued.
type OpenedCut = (
    Uuid,
    String,
    String,
    bool,
    bool,
    bool,
    chrono::DateTime<chrono::Utc>,
);

/// The cuts a person opened, whose extraction is still queued (within
/// its hour, past what it may wait for): each starts its chain (keyed by its extraction job), once, when
/// nothing it reads is still being made ([`waits_for`]).
async fn opened_cuts(
    pool: &PgPool,
    chains: &dyn Chains,
    catalog: &dyn Catalog,
) -> Result<u32, sqlx::Error> {
    let cuts: Vec<OpenedCut> = sqlx::query_as(
        "SELECT j.id, c.dataset, c.cut::text,
                j.created_at > now() - make_interval(hours => $2),
                j.created_at > now() - make_interval(secs => $3),
                j.created_at > now() - make_interval(mins => $4), j.created_at
           FROM quality.cuts c
           JOIN quality.jobs j ON j.id = c.extract_job
          WHERE c.schedule_id IS NULL AND c.state = 'extracting'
            AND j.kind = 'extract' AND j.state = 'queued'
            AND j.created_at > now() - make_interval(hours => $2 + 1)
            AND NOT EXISTS (SELECT 1 FROM quality.chain_starts s WHERE s.job = j.id)
          ORDER BY j.created_at LIMIT $1",
    )
    .bind(ROUND)
    .bind(i32::try_from(crate::cut_order::LONGEST_WAIT_HOURS).unwrap_or(6))
    .bind(f64::from(WAITS_FOR_TASK_SECS))
    .bind(BUCKET_WAIT_MINUTES)
    .fetch_all(pool)
    .await?;
    let mut started = 0;
    for (job, dataset, cut, may_wait, young, fresh, queued_at) in cuts {
        let (mapping, domains, snapshot) = match catalog.snapshot(&dataset).await {
            Ok(Some(s)) => match Mapping::parse(&s.mapping) {
                Ok(m) => (m, crate::job_inputs::checks_domains(&s), s),
                Err(_) => {
                    tracing::warn!(job = %job, dataset, "its cut's mapping does not parse");
                    continue;
                }
            },
            Ok(None) => {
                tracing::warn!(job = %job, dataset, "its cut's dataset has no mapping");
                continue;
            }
            Err(e) => {
                tracing::warn!(job = %job, dataset, "reading its cut's mapping: {e}");
                continue;
            }
        };
        if may_wait {
            if let Some(Waits(why, of)) =
                waits_for(pool, catalog, &dataset, &mapping, &snapshot, &cut, fresh).await?
            {
                tracing::debug!(job = %job, dataset, why, of, "its cut waits");
                if let Ok(day) = cut.parse() {
                    let until = queued_at + wait_limit(why, of.as_deref());
                    crate::notices::read::note_wait(
                        pool,
                        &dataset,
                        day,
                        why,
                        of.as_deref(),
                        Some(until),
                    )
                    .await?;
                }
                continue;
            }
        }
        let mut steps = cut_steps(&dataset, &cut, &mapping, domains);
        before_extract(pool, &mapping, &mut steps).await?;
        crate::prepare_check::check(&mapping, &mut steps).await;
        if let Some(setup) = catalog_of_cut(pool, &mapping).await? {
            steps.insert(0, setup);
        }
        let labels = crate::orchestrator_flows::labels(
            "cut",
            Some(&dataset),
            &json!({ "cut": cut, "source": mapping.from.as_ref().map(|f| f.value.source.clone()) }),
        );
        let Ok(task) = task_of(|t| t.task_for_cut(&dataset), labels, young) else {
            continue;
        };
        let started_now = keep(pool, chains, job, "extract", &steps, task.as_ref()).await?;
        if started_now {
            if let Ok(day) = cut.parse() {
                crate::notices::read::clear_wait(pool, &dataset, day).await?;
            }
        }
        started += u32::from(started_now);
    }
    Ok(started)
}

/// Starts `job`'s chain of `steps` and keeps it; whether it started.
async fn keep(
    pool: &PgPool,
    chains: &dyn Chains,
    job: Uuid,
    kind: &str,
    steps: &[Step],
    task: Option<&ChainTask>,
) -> Result<bool, sqlx::Error> {
    match chains.start(job, steps, task).await {
        Ok(chain) => {
            // Its steps kept as a fire keeps them: a cut's notification
            // counts them (decision 0113 of the core, slice 3).
            sqlx::query(
                "INSERT INTO quality.chain_starts (job, chain_id, steps) VALUES ($1, $2, $3)
                 ON CONFLICT DO NOTHING",
            )
            .bind(job)
            .bind(&chain)
            .bind(json!({ "steps": steps }))
            .execute(pool)
            .await?;
            let task = task.map(|t| t.key.as_str());
            tracing::info!(job = %job, kind, chain, task, "chain started");
            Ok(true)
        }
        Err(e) => {
            tracing::warn!(job = %job, kind, "starting its chain: {e}");
            Ok(false)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A kind the queue allows is handed over as a chain of its own, or
    /// is one of those listed here, which start otherwise: a new kind
    /// left out of both (as `dataset_dashboard` once was) would stay
    /// queued for ever.
    #[test]
    fn every_kind_the_queue_allows_is_on_demand_or_starts_otherwise() {
        // A cut's steps (its chain is keyed by its extraction), the
        // schedules' maintenance, and the lake's listing, which the
        // runner takes from the queue.
        const OTHERWISE: &[&str] = &["extract", "evaluate", "maintain", "lake_tables"];
        for kind in crate::queue_ready::KINDS {
            assert!(
                ON_DEMAND.contains(&kind) ^ OTHERWISE.contains(&kind),
                "{kind}: on demand, or started otherwise (not both)"
            );
        }
        for kind in ON_DEMAND
            .iter()
            .chain(ONE_PER_DATASET)
            .chain(ONE_PER_SOURCE)
        {
            assert!(
                crate::queue_ready::KINDS.contains(kind),
                "{kind}: the queue allows it"
            );
        }
        for kind in ONE_PER_DATASET {
            assert!(
                ON_DEMAND.contains(kind),
                "{kind}: one per dataset, so on demand"
            );
        }
        for kind in ONE_PER_SOURCE {
            assert!(
                ON_DEMAND.contains(kind),
                "{kind}: one per source, so on demand"
            );
        }
    }

    #[test]
    fn a_step_carries_what_the_bundle_is_asked_with_only() {
        let s = step_of(
            "records",
            None,
            &json!({ "source": "core", "table": "public.loans", "by": "someone" }),
        );
        assert_eq!(s.parameters, json!({ "source": "core" }));
        let t = step_of(
            "test_rule",
            Some("loans"),
            &json!({ "cut": "2026-10-31", "yaml": "rules" }),
        );
        assert_eq!(
            t.parameters,
            json!({ "dataset": "loans", "cut": "2026-10-31" })
        );
    }
}

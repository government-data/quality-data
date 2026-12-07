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
use crate::schedules_api::{cut_steps, Step};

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
];

/// The longest a cut a person opened waits for what it reads.
const LONGEST_WAIT_MINUTES: i32 = 30;

/// The most jobs handed over in one round.
const ROUND: i64 = 50;

/// The port to the orchestrator.
#[async_trait]
pub trait Chains: Send + Sync {
    /// Starts `job`'s chain of `steps`; the orchestrator's chain id.
    async fn start(&self, job: Uuid, steps: &[Step]) -> Result<String, String>;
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
    let jobs: Vec<(Uuid, String, Option<String>, Value)> = sqlx::query_as(
        "SELECT j.id, j.kind, j.dataset, j.parameters FROM quality.jobs j
          WHERE j.kind = ANY($1) AND j.state = 'queued'
            AND j.created_at > now() - interval '1 hour'
            AND NOT EXISTS (SELECT 1 FROM quality.chain_starts c WHERE c.job = j.id)
          ORDER BY j.created_at LIMIT $2",
    )
    .bind(&kinds)
    .bind(ROUND)
    .fetch_all(pool)
    .await?;
    let mut started = 0;
    for (id, kind, dataset, parameters) in jobs {
        let mut steps = Vec::with_capacity(2);
        if let Some(setup) = catalog_first(pool, &kind, &parameters).await? {
            steps.push(setup);
        }
        steps.push(step_of(&kind, dataset.as_deref(), &parameters));
        started += u32::from(keep(pool, chains, id, &kind, &steps).await?);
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
/// anything: its catalog's listing under way (the source was just saved:
/// its prepare would read the listing before it), or a dataset its rules
/// read whose cut of the same day has no silver yet (its evaluate would
/// read that dataset's silver before the day's load is in it). Asked again
/// on every round, up to [`LONGEST_WAIT_MINUTES`]: then the chain starts anyway
/// (two datasets whose rules read each other), and its prepare or
/// evaluate says why if it is still not ready.
async fn waits_for(
    pool: &PgPool,
    mapping: &Mapping,
    snapshot: &crate::catalog::CatalogSnapshot,
    cut: &str,
) -> Result<Option<&'static str>, sqlx::Error> {
    if let Some(from) = mapping.from.as_ref() {
        let key =
            crate::source_catalog::key_of(pool, &from.value.source, from.value.database(), false)
                .await?;
        if let Some(key) = key {
            if crate::job_inputs::listing_under_way(pool, &key).await? {
                return Ok(Some("source_listing"));
            }
        }
    }
    // Rules that do not compile wait for nothing: the evaluate refuses them.
    let files = snapshot
        .rules
        .iter()
        .map(|r| (r.file.as_str(), r.yaml.as_str()));
    let Ok(compiled) =
        crate::rules_compile::compile_rules(&mapping.schema(), files, Some(&snapshot.others))
    else {
        return Ok(None);
    };
    let others: Vec<&str> = compiled
        .referenced
        .values()
        .map(|(_, _, dataset)| dataset.as_str())
        .collect();
    if others.is_empty() {
        return Ok(None);
    }
    let running: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM quality.cuts c
          WHERE c.dataset = ANY($1) AND c.cut = $2::date
            AND c.state NOT IN ('done', 'failed')
            AND NOT EXISTS (
                SELECT 1 FROM quality.job_bundles b
                  JOIN quality.job_reports r ON r.run = b.run
                 WHERE b.kind = 'derive' AND r.state = 'done'
                   AND b.dataset = c.dataset AND b.cut = c.cut))",
    )
    .bind(&others)
    .bind(cut)
    .fetch_one(pool)
    .await?;
    Ok(running.then_some("reference_cut_running"))
}

/// The cuts a person opened, whose extraction is still queued within its
/// hour: each starts its chain (keyed by its extraction job), once, when
/// nothing it reads is still being made ([`waits_for`]).
async fn opened_cuts(
    pool: &PgPool,
    chains: &dyn Chains,
    catalog: &dyn Catalog,
) -> Result<u32, sqlx::Error> {
    let cuts: Vec<(Uuid, String, String, bool)> = sqlx::query_as(
        "SELECT j.id, c.dataset, c.cut::text,
                j.created_at > now() - make_interval(mins => $2) FROM quality.cuts c
           JOIN quality.jobs j ON j.id = c.extract_job
          WHERE c.schedule_id IS NULL AND c.state = 'extracting'
            AND j.kind = 'extract' AND j.state = 'queued'
            AND j.created_at > now() - interval '1 hour'
            AND NOT EXISTS (SELECT 1 FROM quality.chain_starts s WHERE s.job = j.id)
          ORDER BY j.created_at LIMIT $1",
    )
    .bind(ROUND)
    .bind(LONGEST_WAIT_MINUTES)
    .fetch_all(pool)
    .await?;
    let mut started = 0;
    for (job, dataset, cut, may_wait) in cuts {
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
            if let Some(why) = waits_for(pool, &mapping, &snapshot, &cut).await? {
                tracing::debug!(job = %job, dataset, why, "its cut waits");
                continue;
            }
        }
        let mut steps = cut_steps(&dataset, &cut, &mapping, domains);
        if let Some(setup) = catalog_of_cut(pool, &mapping).await? {
            steps.insert(0, setup);
        }
        started += u32::from(keep(pool, chains, job, "extract", &steps).await?);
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
) -> Result<bool, sqlx::Error> {
    match chains.start(job, steps).await {
        Ok(chain) => {
            sqlx::query(
                "INSERT INTO quality.chain_starts (job, chain_id) VALUES ($1, $2)
                 ON CONFLICT DO NOTHING",
            )
            .bind(job)
            .bind(&chain)
            .execute(pool)
            .await?;
            tracing::info!(job = %job, kind, chain, "chain started");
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

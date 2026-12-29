//! A quality job's state from the orchestrator's events (decision 0090,
//! ruling 99): a job a person asked for, handed to the orchestrator as a
//! chain ([`crate::chain_starts`]), is running from the first
//! `orchestrator.run.started` of its chain, and done or failed at its
//! `orchestrator.chain.finished` (origin `core-job:<job id>`); a later
//! `chain.finished` of the same job wins, so a failed chain repeated
//! successfully ends done. The events are read in order with the core's
//! own cursor, kept here per topic and version; applying one twice changes
//! nothing. Engine-neutral: any engine the orchestrator runs reports the
//! same events. Only ids and states are read, never a value. The events
//! are the module's copy of the core's (`quality.received_events`, read
//! from the core's `/v1/events`, decision 0107).
//!
//! A cut a person opened (_Run now_, a map's first cut) is a chain keyed
//! by its `extract` job ([`crate::chain_starts`]): that job follows its
//! chain as the others do, and a failed chain also fails its cut, as a
//! fire's does, even when it failed before any run reported (a bundle
//! refused in `prepare`). The event carries no cause: the job's error is
//! the bundle quality refused or the run's failed class when there is one
//! ([`crate::job_failure`]), else `engine`.
//!
//! A chain a schedule fired (origin `core:<schedule>:<epoch>`, ruling 121)
//! belongs to the cut that fire opened: the core kept the fire's answer in
//! `quality.schedule_fires` (the schedule and `fire_at`, the epoch's
//! instant), whose extract step names the dataset and cut. A failed chain
//! marks that cut failed, and its extraction job failed with error
//! `engine`, the one the cuts' history shows; a cut already done or
//! failed, or another fire's (the cut's `schedule_id` and `due_at`), is
//! left as it is.

use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

use crate::chain_starts::ON_DEMAND;

/// The topic of a run's start, at version 1.
pub const RUN_STARTED: &str = "orchestrator.run.started";
/// The topic of a chain's end, at version 1.
pub const CHAIN_FINISHED: &str = "orchestrator.chain.finished";
/// The topic of a run's end, at version 1: kept only when the run failed
/// with a class ([`failed_run`]), so a chain that failed with no report
/// (a run interrupted and repeated until the orchestrator gave up) still
/// says why ([`crate::job_failure`]).
pub const RUN_FINISHED: &str = "orchestrator.run.finished";
/// The version of all three.
pub const VERSION: u32 = 1;
/// The origin of a chain the core started for a job.
const CORE_JOB: &str = "core-job:";
/// The origin of a chain a schedule of the core fired.
const CORE_FIRE: &str = "core:";

/// What an event says of a job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobEvent {
    /// A run of the chain started: its job is running.
    RunStarted { chain_id: String },
    /// The chain ended: its job is done (`succeeded`) or failed.
    ChainFinished { job: Uuid, succeeded: bool },
    /// A schedule's fire's chain ended (ruling 121): `fire_at` is the
    /// fire's instant in seconds since the epoch.
    FireFinished {
        schedule: Uuid,
        fire_at: i64,
        succeeded: bool,
    },
}

/// The event of `topic` with `data`, if it says something of a job the
/// core asked for; `None` for any other (a schedule's chain, a malformed
/// one).
pub fn parse(topic: &str, data: &Value) -> Option<JobEvent> {
    let text = |key: &str| data.get(key).and_then(Value::as_str);
    match topic {
        RUN_STARTED => Some(JobEvent::RunStarted {
            chain_id: text("chain_id").filter(|c| !c.is_empty())?.to_owned(),
        }),
        CHAIN_FINISHED => {
            let origin = text("origin")?;
            let succeeded = match text("state")? {
                "succeeded" => true,
                "failed" => false,
                _ => return None,
            };
            if let Some(job) = origin.strip_prefix(CORE_JOB) {
                return Some(JobEvent::ChainFinished {
                    job: Uuid::parse_str(job).ok()?,
                    succeeded,
                });
            }
            let (schedule, epoch) = origin.strip_prefix(CORE_FIRE)?.split_once(':')?;
            Some(JobEvent::FireFinished {
                schedule: Uuid::parse_str(schedule).ok()?,
                fire_at: epoch.parse().ok()?,
                succeeded,
            })
        }
        _ => None,
    }
}

/// Whether a run's end is worth keeping: it failed (or was lost or timed
/// out) with an error class, in a chain. Ids, states and the class only:
/// the event carries no value.
pub fn failed_run(data: &Value) -> bool {
    let text = |key: &str| data.get(key).and_then(Value::as_str).unwrap_or_default();
    matches!(text("state"), "failed" | "timed_out" | "lost")
        && !text("error_class").is_empty()
        && !text("chain_id").is_empty()
}

/// The kind of an opened cut's chain's job.
const CUT: &str = "extract";

/// Every kind whose job is a chain the core started.
fn kinds() -> Vec<String> {
    ON_DEMAND
        .iter()
        .chain(&[CUT])
        .map(|k| (*k).to_owned())
        .collect()
}

/// Writes what `event` says into the job's row; whether a row changed.
pub async fn apply(pool: &PgPool, event: &JobEvent) -> Result<bool, sqlx::Error> {
    let done = match event {
        JobEvent::RunStarted { chain_id } => {
            sqlx::query(
                "UPDATE quality.jobs j SET state = 'running',
                        started_at = coalesce(j.started_at, now())
                   FROM quality.chain_starts c
                  WHERE c.chain_id = $1 AND c.job = j.id
                    AND j.state = 'queued' AND j.kind = ANY($2)",
            )
            .bind(chain_id)
            .bind(kinds())
            .execute(pool)
            .await?
        }
        JobEvent::ChainFinished { job, succeeded } => {
            return chain_finished(pool, *job, *succeeded).await;
        }
        JobEvent::FireFinished {
            schedule,
            fire_at,
            succeeded,
        } => {
            if *succeeded {
                // Its evaluate's report marks the cut done.
                return Ok(false);
            }
            return fire_failed(pool, *schedule, *fire_at).await;
        }
    };
    Ok(done.rows_affected() > 0)
}

/// A chain the core started for `job` ended: the job done or failed (the
/// last end wins) and, when it failed, the cut it extracts for failed
/// unless it is done; whether a row changed.
async fn chain_finished(pool: &PgPool, job: Uuid, succeeded: bool) -> Result<bool, sqlx::Error> {
    // A failed chain's cause, when quality knows it (the bundle it refused,
    // the run's failed report): the job says it, not only `engine`.
    let cause = if succeeded {
        None
    } else {
        crate::job_failure::cause(pool, job).await?
    };
    let (state, error) = if succeeded {
        ("done", None)
    } else {
        (
            "failed",
            Some(cause.as_ref().map_or("engine", |c| c.class.as_str())),
        )
    };
    let mut tx = pool.begin().await?;
    let job_row: Option<(String, Option<String>)> = sqlx::query_as(
        "UPDATE quality.jobs SET state = $2, error = $3,
                started_at = coalesce(started_at, now()), finished_at = now()
          WHERE id = $1 AND kind = ANY($4)
            AND (state IS DISTINCT FROM $2 OR error IS DISTINCT FROM $3)
            AND error IS DISTINCT FROM 'cancelled'
          RETURNING kind, dataset",
    )
    .bind(job)
    .bind(state)
    .bind(error)
    .bind(kinds())
    .fetch_optional(&mut *tx)
    .await?;
    // Also when the job was failed already: a cut is never left open.
    let cuts: Vec<(String, chrono::NaiveDate)> = if succeeded {
        Vec::new()
    } else {
        sqlx::query_as(
            "UPDATE quality.cuts c SET state = 'failed'
               FROM quality.jobs j
              WHERE c.extract_job = $1 AND j.id = c.extract_job AND j.kind = $2
                AND c.state IN ('extracting', 'evaluating')
              RETURNING c.dataset, c.cut",
        )
        .bind(job)
        .bind(CUT)
        .fetch_all(&mut *tx)
        .await?
    };
    tx.commit().await?;
    let kind = job_row.as_ref().map(|(k, _)| k.clone());
    if let (Some((kind, dataset)), false) = (&job_row, succeeded) {
        // A cut that will not be evaluated is an error a person must see;
        // another job's chain (a console query, a listing) a warning
        // (sdk decision 0027, point 4). Why: the run's own line before it.
        let dataset = dataset.as_deref().unwrap_or("-");
        if let Some((cut_dataset, cut)) = cuts.first() {
            let why = failure_of(pool, cut_dataset, &cut.to_string()).await;
            tracing::error!(
                job = %job,
                kind,
                dataset = cut_dataset,
                cut = %cut,
                run = why.run,
                error = why.error,
                statement = why.statement,
                cause = why.cause,
                "a cut failed: its chain ended without it"
            );
        } else {
            let (error, cause) = cause.as_ref().map_or(("engine", ""), |c| {
                (c.class.as_str(), c.message.as_deref().unwrap_or(""))
            });
            tracing::warn!(job = %job, kind, dataset, error, cause, "a chain failed");
        }
    }
    Ok(kind.is_some() || !cuts.is_empty())
}

/// The cut a failed fire's chain belongs to, marked failed with its
/// extraction job; `false` when the fire, its extract step or an open cut
/// of that fire is not there.
async fn fire_failed(pool: &PgPool, schedule: Uuid, fire_at: i64) -> Result<bool, sqlx::Error> {
    let steps: Option<Value> = sqlx::query_scalar(
        "SELECT steps FROM quality.schedule_fires
          WHERE schedule = $1 AND fire_at = to_timestamp($2::float8)",
    )
    .bind(schedule)
    .bind(fire_at)
    .fetch_optional(pool)
    .await?;
    let Some((dataset, cut)) = steps.as_ref().and_then(extract_of) else {
        return Ok(false);
    };
    let mut tx = pool.begin().await?;
    let job: Option<Option<Uuid>> = sqlx::query_scalar(
        "UPDATE quality.cuts SET state = 'failed'
          WHERE dataset = $1 AND cut = $2::date AND schedule_id = $3
            AND due_at = to_timestamp($4::float8) AND state IN ('extracting', 'evaluating')
          RETURNING extract_job",
    )
    .bind(&dataset)
    .bind(&cut)
    .bind(schedule)
    .bind(fire_at)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(job) = job else {
        return Ok(false);
    };
    sqlx::query(
        "UPDATE quality.jobs SET state = 'failed', error = 'engine', finished_at = now()
          WHERE id = $1 AND state NOT IN ('done', 'failed')",
    )
    .bind(job)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    let job = job.map(|j| j.to_string()).unwrap_or_default();
    let why = failure_of(pool, &dataset, &cut).await;
    tracing::error!(
        job,
        %schedule,
        dataset,
        cut,
        run = why.run,
        error = why.error,
        statement = why.statement,
        cause = why.cause,
        "a scheduled cut failed: its fire's chain ended without it"
    );
    Ok(true)
}

/// Why a cut failed, as its newest failed run since the cut was opened
/// reported it: the run, its error class, the first failed statement and
/// the engine's message on it. Named on the cut's failure line, which the
/// observability module's alert reads (sdk decision 0027); every field
/// empty when no run reported a failure (a bundle refused) or on a read
/// error, which does not stop the cut being marked failed.
#[derive(Debug, Default)]
struct Failure {
    run: String,
    error: String,
    statement: String,
    cause: String,
}

async fn failure_of(pool: &PgPool, dataset: &str, cut: &str) -> Failure {
    let row: Result<Option<(String, String, String, String)>, sqlx::Error> = sqlx::query_as(
        "SELECT r.run, COALESCE(r.error_class, ''), COALESCE(f.st->>'id', ''),
                COALESCE(f.st->>'message', '')
           FROM quality.cuts c
           JOIN quality.job_bundles b ON b.dataset = c.dataset AND b.cut = c.cut
           JOIN quality.job_reports r ON r.run = b.run
           LEFT JOIN LATERAL (
                SELECT st FROM jsonb_array_elements(r.report->'statements') st
                 WHERE st->>'state' = 'failed' LIMIT 1) f ON true
          WHERE c.dataset = $1 AND c.cut = $2::date
            AND r.state = 'failed' AND r.received_at >= c.fired_at
          ORDER BY r.received_at DESC
          LIMIT 1",
    )
    .bind(dataset)
    .bind(cut)
    .fetch_optional(pool)
    .await;
    match row {
        Ok(Some((run, error, statement, cause))) => Failure {
            run,
            error,
            statement,
            cause,
        },
        Ok(None) => Failure::default(),
        Err(e) => {
            tracing::warn!(dataset, cut, "a failed cut's cause was not read: {e}");
            Failure::default()
        }
    }
}

/// At the core's start (decision 0090): every cut still extracting or
/// evaluating whose chain has already ended, by a stored
/// `orchestrator.chain.finished` of its extract job's chain or of its
/// fire's, marked failed with its jobs (error `engine`), whatever that end
/// was: nothing moves it any more. How many cuts; running it twice
/// changes nothing.
pub async fn settle_ended(pool: &PgPool) -> Result<u64, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let jobs: Vec<(Option<Uuid>, Option<Uuid>)> = sqlx::query_as(
        "UPDATE quality.cuts c SET state = 'failed'
          WHERE c.state IN ('extracting', 'evaluating')
            AND EXISTS (
                SELECT 1 FROM quality.received_events e
                 WHERE e.topic = $1 AND e.version = $2
                   AND (e.data->>'origin' = $3 || c.extract_job::text
                        OR e.data->>'origin' = $4 || c.schedule_id::text || ':'
                           || extract(epoch FROM c.due_at)::bigint::text))
          RETURNING c.extract_job, c.evaluate_job",
    )
    .bind(CHAIN_FINISHED)
    .bind(i32::try_from(VERSION).unwrap_or(1))
    .bind(CORE_JOB)
    .bind(CORE_FIRE)
    .fetch_all(&mut *tx)
    .await?;
    let ids: Vec<Uuid> = jobs.iter().flat_map(|(a, b)| [*a, *b]).flatten().collect();
    sqlx::query(
        "UPDATE quality.jobs SET state = 'failed', error = 'engine',
                started_at = coalesce(started_at, now()), finished_at = now()
          WHERE id = ANY($1) AND state NOT IN ('done', 'failed')",
    )
    .bind(&ids)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(jobs.len() as u64)
}

/// The dataset and cut of a fire's extract step, as the core answered it.
fn extract_of(steps: &Value) -> Option<(String, String)> {
    let p = steps
        .get("steps")?
        .as_array()?
        .iter()
        .find(|s| s.get("kind").and_then(Value::as_str) == Some("extract"))?
        .get("parameters")?;
    let text = |k: &str| p.get(k).and_then(Value::as_str).map(str::to_owned);
    Some((text("dataset")?, text("cut")?))
}

/// Where the core has read `topic` at `version` to; 0 when it never has.
pub async fn cursor(pool: &PgPool, topic: &str, version: u32) -> Result<i64, sqlx::Error> {
    let seq: Option<i64> = sqlx::query_scalar(
        "SELECT seq FROM quality.event_cursors WHERE topic = $1 AND version = $2",
    )
    .bind(topic)
    .bind(i32::try_from(version).unwrap_or(i32::MAX))
    .fetch_optional(pool)
    .await?;
    Ok(seq.unwrap_or(0))
}

/// The core has applied `topic` at `version` up to `seq`; it never goes
/// back.
pub async fn confirm(
    pool: &PgPool,
    topic: &str,
    version: u32,
    seq: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO quality.event_cursors (topic, version, seq) VALUES ($1, $2, $3)
         ON CONFLICT (topic, version)
         DO UPDATE SET seq = greatest(quality.event_cursors.seq, EXCLUDED.seq),
                       updated_at = now()",
    )
    .bind(topic)
    .bind(i32::try_from(version).unwrap_or(i32::MAX))
    .bind(seq)
    .execute(pool)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const JOB: &str = "0b9c6a1e-0000-4000-8000-000000000201";

    #[test]
    fn only_a_core_jobs_chain_and_a_known_state_say_something() {
        assert_eq!(
            parse(RUN_STARTED, &json!({ "run_id": "r", "chain_id": "c-1" })),
            Some(JobEvent::RunStarted {
                chain_id: "c-1".into()
            })
        );
        assert_eq!(parse(RUN_STARTED, &json!({ "run_id": "r" })), None);
        let finished = |origin: &str, state: &str| {
            parse(
                CHAIN_FINISHED,
                &json!({ "chain_id": "c-1", "state": state, "origin": origin }),
            )
        };
        assert_eq!(
            finished(&format!("core-job:{JOB}"), "failed"),
            Some(JobEvent::ChainFinished {
                job: Uuid::parse_str(JOB).unwrap(),
                succeeded: false
            })
        );
        assert_eq!(
            finished("core:s-1:1764000000", "succeeded"),
            None,
            "no uuid"
        );
        assert_eq!(
            finished(&format!("core:{JOB}:1764000000"), "failed"),
            Some(JobEvent::FireFinished {
                schedule: Uuid::parse_str(JOB).unwrap(),
                fire_at: 1_764_000_000,
                succeeded: false
            })
        );
        assert_eq!(finished(&format!("core:{JOB}:soon"), "failed"), None);
        assert_eq!(finished("core-job:not-a-uuid", "succeeded"), None);
        assert_eq!(finished(&format!("core-job:{JOB}"), "lost"), None);
        assert_eq!(parse("orchestrator.run.finished", &json!({})), None);
    }

    #[test]
    fn only_a_failed_runs_end_with_a_class_is_kept() {
        let run = |state: &str, class: Option<&str>, chain: Option<&str>| {
            let mut v = json!({ "run_id": "r", "state": state });
            if let Some(c) = class {
                v["error_class"] = json!(c);
            }
            if let Some(c) = chain {
                v["chain_id"] = json!(c);
            }
            v
        };
        assert!(failed_run(&run(
            "failed",
            Some("trino_unavailable"),
            Some("c")
        )));
        assert!(failed_run(&run(
            "lost",
            Some("engine_unavailable"),
            Some("c")
        )));
        assert!(!failed_run(&run("succeeded", None, Some("c"))));
        assert!(!failed_run(&run("failed", None, Some("c"))));
        assert!(!failed_run(&run("failed", Some(""), Some("c"))));
        assert!(!failed_run(&run("failed", Some("x"), None)));
        assert!(!failed_run(&run("cancelled", Some("cancelled"), Some("c"))));
    }
}

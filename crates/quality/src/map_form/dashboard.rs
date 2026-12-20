//! A dataset's own dashboard (decision 0111, point 5): the mapping's
//! `dashboard` switch is written to gold (`dataset_dashboards`, read by
//! bi-superset's reconciler through `v_dataset_dashboards`) by a
//! `dataset_dashboard` job, queued on every save of the switch and, when
//! gold may differ, after an evaluation.
//!
//! How it converges (one place decides: this module):
//! - the job carries no value: it reads the switch from the mapping on
//!   `main` when its bundle is compiled ([`read_for`]), so the newest
//!   saved value is what it writes;
//! - [`sync`] queues one unless a job is queued that has not read the
//!   mapping yet (parameters `{}`): the mapping was saved before, so that
//!   job will read it. A job claims its read ([`read_for`] marks it
//!   `{"read": true}`) before reading, so a save that comes after the
//!   claim queues another job;
//! - the orchestrator gets one such job per dataset at a time
//!   ([`crate::chain_starts::ONE_PER_DATASET`]): two runs never write the
//!   row together, and the later one, which read later, writes last.

use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::catalog::Catalog;
use crate::mapping::Mapping;

/// The job's kind.
pub const JOB_KIND: &str = "dataset_dashboard";

/// What the dataset's row should say: shown or not, and the dashboard's
/// title.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wanted {
    pub shown: bool,
    pub title: String,
}

impl Wanted {
    /// From the dataset's mapping.
    pub fn of(dataset: &str, mapping: &Mapping) -> Self {
        let table = mapping.from.as_ref().map(|f| f.value.table.as_str());
        Self {
            shown: mapping.dashboard_shown(),
            title: super::dto::dashboard_title(table.unwrap_or(dataset)),
        }
    }

    /// As a job's parameters record it once read.
    pub fn parameters(&self) -> Value {
        json!({ "shown": self.shown, "title": self.title })
    }
}

/// Queues the job that writes `dataset`'s row as its mapping says when
/// the job runs, unless one is queued that has not read the mapping yet;
/// the job queued, if any. Call it after the mapping is saved.
pub async fn sync(pool: &PgPool, dataset: &str) -> Result<Option<Uuid>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    // Two saves at once: the second waits and sees the first's job.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('quality.dataset_dashboard:' || $1))")
        .bind(dataset)
        .execute(&mut *tx)
        .await?;
    let waiting: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM quality.jobs
                 WHERE kind = $1 AND dataset = $2 AND state = 'queued'
                   AND parameters = '{}'::jsonb
                   AND created_at > now() - interval '1 hour')",
    )
    .bind(JOB_KIND)
    .bind(dataset)
    .fetch_one(&mut *tx)
    .await?;
    if waiting {
        tx.commit().await?;
        return Ok(None);
    }
    let job = crate::firing::queue_job(&mut tx, JOB_KIND, Some(dataset), &json!({})).await?;
    tx.commit().await?;
    Ok(Some(job))
}

/// The job `run`'s values, read from `dataset`'s mapping on `main` now:
/// the job is marked as reading first (a save after this queues another
/// job), then marked with what it read. `None` when `run` is not such a
/// job or the dataset has no mapping.
pub async fn read_for(
    pool: &PgPool,
    catalog: &dyn Catalog,
    run: &str,
    dataset: &str,
) -> Result<Option<Wanted>, String> {
    let Ok(id) = Uuid::parse_str(run) else {
        return Ok(None);
    };
    let claimed = sqlx::query(
        "UPDATE quality.jobs SET parameters = '{\"read\": true}'::jsonb
          WHERE id = $1 AND kind = $2 AND dataset = $3",
    )
    .bind(id)
    .bind(JOB_KIND)
    .bind(dataset)
    .execute(pool)
    .await
    .map_err(|e| e.to_string())?;
    if claimed.rows_affected() == 0 {
        return Ok(None);
    }
    let Some(snapshot) = catalog.snapshot(dataset).await? else {
        return Ok(None);
    };
    let mapping = Mapping::parse(&snapshot.mapping).map_err(|e| format!("{e:?}"))?;
    let wanted = Wanted::of(dataset, &mapping);
    sqlx::query("UPDATE quality.jobs SET parameters = $2 WHERE id = $1")
        .bind(id)
        .bind(wanted.parameters())
        .execute(pool)
        .await
        .map_err(|e| e.to_string())?;
    Ok(Some(wanted))
}

/// What the job `run` of `dataset` writes, for its bundle: [`read_for`],
/// or why it cannot compile (`job_incomplete`, `catalog_not_configured`,
/// `no_mapping`, `compile_failed`).
pub async fn compiled(
    pool: &PgPool,
    catalog: Option<&dyn Catalog>,
    run: &str,
    dataset: Option<&str>,
) -> Result<Wanted, &'static str> {
    let dataset = dataset.ok_or("job_incomplete")?;
    let catalog = catalog.ok_or("catalog_not_configured")?;
    read_for(pool, catalog, run, dataset)
        .await
        .map_err(|e| {
            tracing::error!("job compile: dataset dashboard: {e}");
            "compile_failed"
        })?
        .ok_or("no_mapping")
}

/// Whether the dataset's newest job leaves gold as `wanted`: it has not
/// read the mapping yet, or it read `wanted` and did not fail.
pub fn newest_holds(newest: Option<(&str, &Value)>, wanted: &Wanted) -> bool {
    match newest {
        None => false,
        Some(("failed", _)) => false,
        Some((_, p)) => *p == json!({}) || *p == wanted.parameters(),
    }
}

/// After an evaluation of `dataset`: a job queued when its newest one
/// does not leave gold as the mapping says (none yet, it failed, or it
/// wrote another value).
pub async fn after_evaluate(
    pool: &PgPool,
    catalog: &dyn Catalog,
    dataset: &str,
) -> Result<(), String> {
    let Some(snapshot) = catalog.snapshot(dataset).await? else {
        return Ok(());
    };
    let mapping = Mapping::parse(&snapshot.mapping).map_err(|e| format!("{e:?}"))?;
    let wanted = Wanted::of(dataset, &mapping);
    let newest: Option<(String, Value)> = sqlx::query_as(
        "SELECT state, parameters FROM quality.jobs
          WHERE kind = $1 AND dataset = $2 ORDER BY created_at DESC LIMIT 1",
    )
    .bind(JOB_KIND)
    .bind(dataset)
    .fetch_optional(pool)
    .await
    .map_err(|e| e.to_string())?;
    if !newest_holds(newest.as_ref().map(|(s, p)| (s.as_str(), p)), &wanted) {
        sync(pool, dataset).await.map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wanted(shown: bool) -> Wanted {
        Wanted {
            shown,
            title: "Quality · T".into(),
        }
    }

    #[test]
    fn gold_is_rewritten_unless_the_newest_job_writes_what_the_mapping_says() {
        let on = wanted(true);
        assert!(!newest_holds(None, &on), "never written");
        assert!(
            newest_holds(Some(("queued", &json!({}))), &on),
            "not read yet: it will read it"
        );
        assert!(newest_holds(Some(("done", &on.parameters())), &on));
        assert!(!newest_holds(
            Some(("done", &wanted(false).parameters())),
            &on
        ));
        assert!(!newest_holds(Some(("failed", &on.parameters())), &on));
        assert!(
            !newest_holds(Some(("running", &json!({"read": true}))), &on),
            "reading now: what it read is not known"
        );
    }
}

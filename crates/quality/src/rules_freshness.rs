//! A console statement's or entity lookup's grant reaches Trino only with
//! its rules: the job grants route lists each open run's user, and Trino
//! reads that route again once its rules are older than its refresh period
//! (`security.refresh-period`, 10 s in engine-trino). A run that asked for
//! its token right after it was queued could reach a coordinator still on
//! the rules read before it, and fail with "Access Denied: Cannot access
//! catalog lake" (about one console statement in two).
//!
//! So the token of such a run waits until the rules Trino holds were read
//! after the run was queued: either the route answered with the open runs
//! read after it, or the refresh period (and a margin) went by since it
//! (Trino reads its rules again on the next check after that, whatever the
//! route did). At most [`REFRESH`] + [`MARGIN`].

use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

/// Trino's `security.refresh-period` in engine-trino.
pub const REFRESH: Duration = Duration::from_secs(10);
/// Beside it, for the coordinator's own reading and clocks.
pub const MARGIN: Duration = Duration::from_secs(1);
const STEP: Duration = Duration::from_millis(250);

/// When the newest job grants answer read the open runs (Unix microseconds).
static SERVED: AtomicI64 = AtomicI64::new(i64::MIN);

/// The job grants route answered with the open runs it read at `read_at`.
pub fn served(read_at: DateTime<Utc>) {
    SERVED.fetch_max(read_at.timestamp_micros(), Ordering::Relaxed);
}

/// Whether the rules read at the newest answer, or Trino's next reading
/// at `now`, hold a run queued at `queued`.
pub fn fresh_for(queued: DateTime<Utc>, now: DateTime<Utc>) -> bool {
    let served = SERVED.load(Ordering::Relaxed);
    let after = chrono::Duration::from_std(REFRESH + MARGIN).unwrap_or_default();
    served > queued.timestamp_micros() || now >= queued + after
}

/// Wait until Trino's rules hold the run `job` (queued at its job's
/// `created_at`); without that time (no such job), no wait.
pub async fn wait_for_rules(pool: &PgPool, job: Uuid) {
    let queued: Option<DateTime<Utc>> =
        match sqlx::query_scalar("SELECT created_at FROM quality.jobs WHERE id = $1")
            .bind(job)
            .fetch_optional(pool)
            .await
        {
            Ok(q) => q,
            Err(e) => {
                tracing::warn!(run = %job, "reading when the run was queued: {e}");
                None
            }
        };
    let Some(queued) = queued else { return };
    let started = std::time::Instant::now();
    while !fresh_for(queued, Utc::now()) && started.elapsed() < REFRESH + MARGIN {
        tokio::time::sleep(STEP).await;
    }
    tracing::debug!(run = %job, waited_ms = started.elapsed().as_millis() as u64, "Trino's rules hold the run");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_waits_for_an_answer_read_after_it_or_the_refresh_period() {
        let queued = Utc::now() + chrono::Duration::days(3650);
        assert!(!fresh_for(queued, queued));
        assert!(!fresh_for(queued, queued + chrono::Duration::seconds(10)));
        assert!(fresh_for(queued, queued + chrono::Duration::seconds(11)));
        served(queued - chrono::Duration::milliseconds(1));
        assert!(!fresh_for(queued, queued), "an answer read before the run");
        served(queued + chrono::Duration::milliseconds(1));
        assert!(fresh_for(queued, queued), "an answer read after the run");
    }
}

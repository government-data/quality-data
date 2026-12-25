//! The order between cuts that the rules declare: a dataset whose rules
//! read another (`references:`) has its cut of a day run after that
//! dataset's cut of the same day has its silver. Before, a cut read the
//! other's silver as it found it: no table on its first cut, no rows of the
//! day while the other's cut was still running.
//!
//! A cut waits before its chain starts: one a person opened, at each round
//! of [`crate::chain_starts`]; a schedule's fire, by not answering it yet
//! (425): the orchestrator keeps the fire due and asks again. A cut waits
//! for a referenced dataset whose cut of that day is open without its
//! silver, or not open yet while one of its schedules fires for that day
//! (fired already or still to fire: 2026-12-25, a clientes cut opened
//! before detallado's schedule fired ran, and its evaluate was refused
//! `reference_cut_missing`); never
//! for one whose rules read it back (they would wait for each other), and
//! never past [`LONGEST_WAIT_HOURS`]: then it runs, and its evaluate says
//! why if the other's silver is still not there.

use chrono::{DateTime, Duration, NaiveDate, Utc};
use sqlx::PgPool;

use crate::catalog::{Catalog, CatalogSnapshot};
use crate::mapping::Mapping;
use crate::schedule::{cut_date, Target};

/// The longest a cut waits for what its rules read.
pub const LONGEST_WAIT_HOURS: i64 = 6;

/// Whether a cut asked at `asked` may still wait at `now`.
#[must_use]
pub fn may_wait(asked: DateTime<Utc>, now: DateTime<Utc>) -> bool {
    now - asked < Duration::hours(LONGEST_WAIT_HOURS)
}

/// The datasets `snapshot`'s rules read, by their references; none when
/// the rules do not compile (the evaluate refuses them).
#[must_use]
pub fn referenced(snapshot: &CatalogSnapshot) -> Vec<String> {
    let Ok(mapping) = Mapping::parse(&snapshot.mapping) else {
        return Vec::new();
    };
    let files = snapshot
        .rules
        .iter()
        .map(|r| (r.file.as_str(), r.yaml.as_str()));
    let Ok(compiled) =
        crate::rules_compile::compile_rules(&mapping.schema(), files, Some(&snapshot.others))
    else {
        return Vec::new();
    };
    let mut out: Vec<String> = compiled
        .referenced
        .into_values()
        .map(|(_, _, dataset)| dataset)
        .collect();
    out.sort();
    out.dedup();
    out
}

/// The dataset `dataset`'s cut of `cut` waits for, if any (seen at `at`).
pub async fn waits_for(
    pool: &PgPool,
    catalog: &dyn Catalog,
    dataset: &str,
    snapshot: &CatalogSnapshot,
    cut: NaiveDate,
    at: DateTime<Utc>,
) -> Result<Option<String>, sqlx::Error> {
    for other in referenced(snapshot) {
        if other == dataset {
            continue;
        }
        // Two datasets whose rules read each other wait for neither.
        let back = match catalog.snapshot(&other).await {
            Ok(Some(s)) => referenced(&s).iter().any(|d| d == dataset),
            Ok(None) => continue,
            Err(e) => {
                tracing::warn!(
                    dataset,
                    other,
                    "reading a referenced dataset's catalog: {e}"
                );
                continue;
            }
        };
        if back {
            continue;
        }
        if pending(pool, &other, cut, at).await? {
            return Ok(Some(other));
        }
    }
    Ok(None)
}

/// Whether `dataset`'s cut of `cut` is still to have its silver: open and
/// not derived, or not open while one of its enabled schedules fires for
/// that day (before or after `at`). Not open and no schedule for that day:
/// no cut to come, nothing to wait for (the evaluate then refuses it as
/// `reference_cut_missing`, naming it).
async fn pending(
    pool: &PgPool,
    dataset: &str,
    cut: NaiveDate,
    at: DateTime<Utc>,
) -> Result<bool, sqlx::Error> {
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
    .await?;
    if let Some((state, derived)) = state {
        return Ok(!derived && state != "done" && state != "failed");
    }
    for s in crate::schedule_store::list(pool).await? {
        let Target::Cut { dataset: d, .. } = &s.spec.target else {
            continue;
        };
        if d != dataset || !s.spec.enabled {
            continue;
        }
        if fires_for(&s.spec, cut, at) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether the schedule fires, within two days either side of `at`, for a
/// cut of `cut`: already fired or still to fire.
fn fires_for(
    spec: &crate::schedule_store::ScheduleSpec,
    cut: NaiveDate,
    at: DateTime<Utc>,
) -> bool {
    let when = spec.when();
    let until = at + Duration::days(2);
    let mut t = at - Duration::days(2);
    // At most every minute of four days.
    for _ in 0..6000 {
        match when.next(t) {
            Ok(Some(next)) if next <= until => {
                if cut_date(next, &spec.timezone).ok() == Some(cut) {
                    return true;
                }
                t = next;
            }
            _ => return false,
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schedule::Rerun;
    use crate::schedule_store::ScheduleSpec;
    use chrono::TimeZone;

    fn monday_at(hour: &str) -> ScheduleSpec {
        ScheduleSpec {
            cron: format!("0 {hour} * * 1"),
            trigger: None,
            timezone: "America/Bogota".into(),
            enabled: true,
            target: Target::Cut {
                dataset: "tx".into(),
                rerun: Rerun::Block,
            },
        }
    }

    #[test]
    fn a_schedule_for_that_day_counts_fired_or_still_to_fire() {
        // Monday 2026-12-07, 05:00 in Bogotá is 10:00 UTC.
        let cut: NaiveDate = "2026-12-07".parse().unwrap();
        let at = Utc.with_ymd_and_hms(2026, 12, 7, 10, 0, 0).unwrap();
        assert!(fires_for(&monday_at("5"), cut, at), "same minute");
        assert!(fires_for(&monday_at("6"), cut, at), "fires later that day");
        let early = Utc.with_ymd_and_hms(2026, 12, 7, 6, 0, 0).unwrap();
        assert!(fires_for(&monday_at("5"), cut, early), "before it fires");
        // A Tuesday has no Monday schedule: no cut to come.
        let tuesday = Utc.with_ymd_and_hms(2026, 12, 8, 10, 0, 0).unwrap();
        assert!(!fires_for(
            &monday_at("5"),
            "2026-12-08".parse().unwrap(),
            tuesday
        ));
    }

    #[test]
    fn a_cut_waits_six_hours_at_most() {
        let asked = Utc.with_ymd_and_hms(2026, 12, 7, 10, 0, 0).unwrap();
        assert!(may_wait(asked, asked + Duration::hours(5)));
        assert!(!may_wait(asked, asked + Duration::hours(6)));
    }
}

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
//! silver, or not open yet (the user's ruling of 2026-12-06, "si hay una
//! dependencia fija se debe respetar el orden": whether a schedule of the
//! other fires for that day or a person has still to run it, 2026-12-28;
//! before, a cut whose reference had no cut and no schedule that day was
//! refused `reference_cut_missing` at once). Never for one whose rules read
//! it back (they would wait for each other), nor for one whose cut of the
//! day failed (it does not move on its own), and never past
//! [`LONGEST_WAIT_HOURS`]: then it runs, and its evaluate says why if the
//! other's silver is still not there.

use chrono::{DateTime, Duration, NaiveDate, Utc};
use sqlx::PgPool;

use crate::catalog::{Catalog, CatalogSnapshot};
use crate::mapping::Mapping;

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

/// The dataset `dataset`'s cut of `cut` waits for, if any.
pub async fn waits_for(
    pool: &PgPool,
    catalog: &dyn Catalog,
    dataset: &str,
    snapshot: &CatalogSnapshot,
    cut: NaiveDate,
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
        if pending(pool, &other, cut).await? {
            return Ok(Some(other));
        }
    }
    Ok(None)
}

/// Whether `dataset`'s cut of `cut` is still to have its silver: open and
/// not derived, or not open yet (a schedule or a person is to open it).
/// One done, derived or failed: nothing to wait for (a failed one makes
/// the evaluate refuse `reference_cut_failed`).
async fn pending(pool: &PgPool, dataset: &str, cut: NaiveDate) -> Result<bool, sqlx::Error> {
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
    Ok(match state {
        Some((state, derived)) => !derived && state != "done" && state != "failed",
        None => true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn a_cut_waits_six_hours_at_most() {
        let asked = Utc.with_ymd_and_hms(2026, 12, 7, 10, 0, 0).unwrap();
        assert!(may_wait(asked, asked + Duration::hours(5)));
        assert!(!may_wait(asked, asked + Duration::hours(6)));
    }
}

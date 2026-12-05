//! An incremental load's days (decision 0109): what each extraction reads,
//! and a cut's window read across the accepted loads that hold it.
//!
//! Each extraction of an `incremental` dataset reads the days from the
//! last accepted load, less its overlap, to its cut (left out), and
//! records them (`quality.load_ranges`). A cut's window is read day by
//! day from the latest load that read each day: an overlap read again or
//! a window reloaded hides what an earlier load held of those days, never
//! adding a second copy. A load with no range recorded (a snapshot's)
//! read its whole window. Bronze and silver stay append-only, one load per
//! `(cut, _load)` (decision 0090, point 5).

use chrono::{Datelike, Days, NaiveDate};
use sqlx::PgPool;

use crate::job_inputs::ACCEPTED_LOAD;
use crate::mapping::{Incremental, ReloadEvery};

/// An accepted load and the days it read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loaded {
    pub cut: NaiveDate,
    /// Its id (`None`: rows from before loads).
    pub load: Option<String>,
    pub first: NaiveDate,
    pub until: NaiveDate,
}

/// Days of a window read from one load: `first`, included, to `until`,
/// left out.
pub type Piece = Loaded;

/// The first day of `days` before `cut`.
fn window_first(cut: NaiveDate, days: u32) -> NaiveDate {
    cut.checked_sub_days(Days::new(days.into()))
        .unwrap_or(NaiveDate::MIN)
}

/// What a new extraction of `cut` reads: from the last load's end less the
/// overlap (never before the window), to the cut; the whole window on a
/// first load, after a gap, or on the first cut of a reload's period.
/// `previous` are the accepted loads of earlier cuts.
pub fn next_range(
    cut: NaiveDate,
    inc: &Incremental<'_>,
    previous: &[Loaded],
) -> (NaiveDate, NaiveDate) {
    let first = window_first(cut, inc.days);
    let earlier: Vec<&Loaded> = previous.iter().filter(|l| l.cut < cut).collect();
    let same_period = |l: &&Loaded| match inc.reload {
        Some(ReloadEvery::Weekly) => l.cut.iso_week() == cut.iso_week(),
        Some(ReloadEvery::Monthly) => (l.cut.year(), l.cut.month()) == (cut.year(), cut.month()),
        None => true,
    };
    if !earlier.iter().any(same_period) {
        return (first, cut);
    }
    let Some(bound) = earlier.iter().map(|l| l.until).max() else {
        return (first, cut);
    };
    let from = bound
        .checked_sub_days(Days::new(inc.overlap_days.into()))
        .unwrap_or(bound);
    // Earlier cuts end before this one: `from` is before `cut`.
    (from.max(first), cut)
}

/// `cut`'s window of `days`, day by day from the latest load (by cut) that
/// read each day, as contiguous pieces in day order. Days no load read are
/// left out.
pub fn pieces(cut: NaiveDate, days: u32, loaded: &[Loaded]) -> Vec<Piece> {
    let mut by_cut: Vec<&Loaded> = loaded.iter().filter(|l| l.cut <= cut).collect();
    by_cut.sort_by_key(|l| l.cut);
    let mut out: Vec<Piece> = Vec::new();
    let mut day = window_first(cut, days);
    while day < cut {
        let owner = by_cut
            .iter()
            .rev()
            .find(|l| l.first <= day && day < l.until);
        let next = day.succ_opt().unwrap_or(cut);
        if let Some(l) = owner {
            match out.last_mut() {
                Some(p) if p.cut == l.cut && p.load == l.load && p.until == day => p.until = next,
                _ => out.push(Piece {
                    cut: l.cut,
                    load: l.load.clone(),
                    first: day,
                    until: next,
                }),
            }
        }
        day = next;
    }
    out
}

/// The accepted load of each of `dataset`'s cuts up to `cut` (included),
/// with the days it read: its recorded range, or its whole window of
/// `days` (a snapshot's).
pub async fn loaded(
    pool: &PgPool,
    dataset: &str,
    cut: NaiveDate,
    days: u32,
) -> Result<Vec<Loaded>, sqlx::Error> {
    let sql = format!(
        "SELECT c.cut, a.load, r.first, r.until FROM quality.cuts c \
         CROSS JOIN LATERAL (SELECT {ACCEPTED_LOAD} AS load) a \
         LEFT JOIN quality.load_ranges r ON r.run::text = a.load \
         WHERE c.dataset = $1 AND c.cut <= $2 AND c.cut > $2 - $3::int \
         ORDER BY c.cut"
    );
    let rows: Vec<(
        NaiveDate,
        Option<String>,
        Option<NaiveDate>,
        Option<NaiveDate>,
    )> = sqlx::query_as(&sql)
        .bind(dataset)
        .bind(cut)
        .bind(i32::try_from(days).unwrap_or(i32::MAX))
        .fetch_all(pool)
        .await?;
    Ok(rows
        .into_iter()
        .map(|(c, load, first, until)| Loaded {
            cut: c,
            load,
            first: first.unwrap_or_else(|| window_first(c, days)),
            until: until.unwrap_or(c),
        })
        .collect())
}

/// Records what the extraction `run` of `dataset`'s `cut` reads.
pub async fn record(
    pool: &PgPool,
    run: uuid::Uuid,
    dataset: &str,
    cut: NaiveDate,
    (first, until): (NaiveDate, NaiveDate),
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO quality.load_ranges (run, dataset, cut, first, until) \
         VALUES ($1, $2, $3, $4, $5) \
         ON CONFLICT (run) DO UPDATE SET first = EXCLUDED.first, until = EXCLUDED.until",
    )
    .bind(run)
    .bind(dataset)
    .bind(cut)
    .bind(first)
    .bind(until)
    .execute(pool)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }

    fn inc(days: u32, overlap_days: u32, reload: Option<ReloadEvery>) -> Incremental<'static> {
        Incremental {
            field: "FechaProceso",
            column: "FechaProceso",
            days,
            overlap_days,
            reload,
        }
    }

    fn l(cut: &str, load: &str, first: &str, until: &str) -> Loaded {
        Loaded {
            cut: d(cut),
            load: Some(load.into()),
            first: d(first),
            until: d(until),
        }
    }

    #[test]
    fn a_first_load_reads_its_whole_window() {
        assert_eq!(
            next_range(d("2026-12-07"), &inc(365, 3, None), &[]),
            (d("2025-12-07"), d("2026-12-07"))
        );
    }

    #[test]
    fn a_next_load_reads_from_the_last_less_its_overlap() {
        let prev = [l("2026-11-30", "a", "2025-11-30", "2026-11-30")];
        assert_eq!(
            next_range(d("2026-12-07"), &inc(365, 3, None), &prev),
            (d("2026-11-27"), d("2026-12-07"))
        );
        // The same cut again reads the same days.
        let again = [
            prev[0].clone(),
            l("2026-12-07", "b", "2026-11-27", "2026-12-07"),
        ];
        assert_eq!(
            next_range(d("2026-12-07"), &inc(365, 3, None), &again),
            (d("2026-11-27"), d("2026-12-07"))
        );
    }

    #[test]
    fn a_gap_past_the_window_reads_it_whole() {
        let prev = [l("2025-01-06", "a", "2024-12-30", "2025-01-06")];
        assert_eq!(
            next_range(d("2026-12-07"), &inc(30, 3, None), &prev),
            (d("2026-11-07"), d("2026-12-07"))
        );
    }

    #[test]
    fn a_reload_reads_the_whole_window_on_its_periods_first_cut() {
        let prev = [l("2026-11-30", "a", "2025-11-30", "2026-11-30")];
        // 2026-12-07 is December's first cut.
        assert_eq!(
            next_range(
                d("2026-12-07"),
                &inc(365, 3, Some(ReloadEvery::Monthly)),
                &prev
            ),
            (d("2025-12-07"), d("2026-12-07"))
        );
        let dec = [l("2026-12-07", "a", "2025-12-07", "2026-12-07")];
        assert_eq!(
            next_range(
                d("2026-12-14"),
                &inc(365, 3, Some(ReloadEvery::Monthly)),
                &dec
            ),
            (d("2026-12-04"), d("2026-12-14"))
        );
        // Weekly: a second cut in the same ISO week reads incrementally.
        let mon = [l("2026-12-07", "a", "2025-12-07", "2026-12-07")];
        assert_eq!(
            next_range(
                d("2026-12-09"),
                &inc(365, 1, Some(ReloadEvery::Weekly)),
                &mon
            ),
            (d("2026-12-06"), d("2026-12-09"))
        );
    }

    #[test]
    fn a_window_reads_each_day_from_the_latest_load_that_read_it() {
        let loaded = [
            l("2026-11-30", "a", "2026-11-20", "2026-11-30"),
            l("2026-12-07", "b", "2026-11-27", "2026-12-07"),
        ];
        assert_eq!(
            pieces(d("2026-12-07"), 15, &loaded),
            vec![
                l("2026-11-30", "a", "2026-11-22", "2026-11-27"),
                l("2026-12-07", "b", "2026-11-27", "2026-12-07"),
            ]
        );
        // An earlier cut's window ignores later loads.
        assert_eq!(
            pieces(d("2026-11-30"), 5, &loaded),
            vec![l("2026-11-30", "a", "2026-11-25", "2026-11-30")]
        );
    }

    #[test]
    fn a_reloaded_day_hides_what_earlier_loads_held_of_it() {
        let loaded = [
            l("2026-11-30", "a", "2026-11-20", "2026-11-30"),
            l("2026-12-07", "b", "2026-11-24", "2026-11-25"),
        ];
        assert_eq!(pieces(d("2026-11-30"), 10, &loaded[..1]).len(), 1);
        assert_eq!(
            pieces(d("2026-12-07"), 17, &loaded),
            vec![
                l("2026-11-30", "a", "2026-11-20", "2026-11-24"),
                l("2026-12-07", "b", "2026-11-24", "2026-11-25"),
                l("2026-11-30", "a", "2026-11-25", "2026-11-30"),
            ]
        );
    }
}

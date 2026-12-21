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

/// What a files dataset's incremental extraction of `cut` covers (decision
/// 0114, point 10): as [`next_range`], through the cut's own day, since it
/// reads the files dated up to and including the cut, whose rows are mostly
/// of their file's day. A database's load leaves the cut's day to the next
/// cut, which reads it again from the source; a file once loaded is not
/// read again, so the load that holds its day must own that day, and no
/// overlap nor reload claims days whose files this load does not read
/// again (they would hide the earlier loads' rows of those days).
pub fn files_range(
    cut: NaiveDate,
    inc: &Incremental<'_>,
    previous: &[Loaded],
) -> (NaiveDate, NaiveDate) {
    let once = Incremental {
        overlap_days: 0,
        reload: None,
        ..*inc
    };
    let (first, until) = next_range(cut, &once, previous);
    (first, until.succ_opt().unwrap_or(until))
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

/// A cut, its accepted load and the range it recorded.
type LoadedRow = (
    NaiveDate,
    Option<String>,
    Option<NaiveDate>,
    Option<NaiveDate>,
);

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
    let rows: Vec<LoadedRow> = sqlx::query_as(&sql)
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

/// Records what the extraction `run` of `dataset`'s `cut` reads: its
/// ranges, replacing any an earlier compile of the run recorded.
pub async fn record(
    pool: &PgPool,
    run: uuid::Uuid,
    dataset: &str,
    cut: NaiveDate,
    ranges: &[(NaiveDate, NaiveDate)],
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM quality.load_ranges WHERE run = $1")
        .bind(run)
        .execute(&mut *tx)
        .await?;
    for (first, until) in ranges {
        sqlx::query(
            "INSERT INTO quality.load_ranges (run, dataset, cut, first, until) \
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(run)
        .bind(dataset)
        .bind(cut)
        .bind(first)
        .bind(until)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}

/// The days of `dataset`'s fingerprint of `cut` (its latest done
/// `fingerprint` run) and of its last accepted cut before it with one,
/// the window that one covered: what [`changed_days`] compares.
pub async fn fingerprints(
    pool: &PgPool,
    dataset: &str,
    cut: NaiveDate,
    days: u32,
) -> Result<Option<(Vec<DayPrint>, Vec<DayPrint>, (NaiveDate, NaiveDate))>, sqlx::Error> {
    let latest = |before: bool| {
        format!(
            "SELECT f.run, f.cut FROM quality.load_fingerprints f \
             JOIN quality.job_reports r ON r.run = f.run::text AND r.state = 'done' \
             WHERE f.dataset = $1 AND f.cut {} $2 \
             ORDER BY f.cut DESC, r.received_at DESC LIMIT 1",
            if before { "<" } else { "=" }
        )
    };
    let now: Option<(uuid::Uuid, NaiveDate)> = sqlx::query_as(&latest(false))
        .bind(dataset)
        .bind(cut)
        .fetch_optional(pool)
        .await?;
    let before: Option<(uuid::Uuid, NaiveDate)> = sqlx::query_as(&latest(true))
        .bind(dataset)
        .bind(cut)
        .fetch_optional(pool)
        .await?;
    let (Some((now, _)), Some((before, then))) = (now, before) else {
        return Ok(None);
    };
    let read = |run: uuid::Uuid| async move {
        let rows: Vec<(NaiveDate, i64, i64)> = sqlx::query_as(
            "SELECT day, row_count, fingerprint FROM quality.load_fingerprints WHERE run = $1",
        )
        .bind(run)
        .fetch_all(pool)
        .await?;
        Ok::<_, sqlx::Error>(
            rows.into_iter()
                .map(|(day, rows, hash)| DayPrint { day, rows, hash })
                .collect::<Vec<_>>(),
        )
    };
    Ok(Some((
        read(before).await?,
        read(now).await?,
        (window_first(then, days), then),
    )))
}

/// Keeps the days `run` reads again because the source changed them.
pub async fn record_corrections(
    pool: &PgPool,
    run: uuid::Uuid,
    dataset: &str,
    cut: NaiveDate,
    changed: &[(NaiveDate, i64, i64)],
) -> Result<(), sqlx::Error> {
    for (day, before, after) in changed {
        sqlx::query(
            "INSERT INTO quality.load_corrections (run, dataset, cut, day, rows_before, rows_after) \
             VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT (run, day) DO NOTHING",
        )
        .bind(run)
        .bind(dataset)
        .bind(cut)
        .bind(day)
        .bind(before)
        .bind(after)
        .execute(pool)
        .await?;
    }
    Ok(())
}

/// The id of a `fingerprint` job's read (quality-jobs' `FINGERPRINTS`).
pub const FINGERPRINTS: &str = "fingerprints";

/// A source's rows and hash on one day (decision 0109, `corrections:
/// fingerprint`), as its own engine computed them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DayPrint {
    pub day: NaiveDate,
    pub rows: i64,
    pub hash: i64,
}

/// A fingerprint's rows (`day`, `row_count`, `fingerprint`); `None` when
/// one is not that shape.
pub fn fingerprints_from_rows(rows: &[Vec<serde_json::Value>]) -> Option<Vec<DayPrint>> {
    let int = |v: &serde_json::Value| v.as_i64().or_else(|| v.as_str()?.parse().ok());
    rows.iter()
        .map(|r| match r.as_slice() {
            [d, n, h] => Some(DayPrint {
                day: d.as_str()?.parse().ok()?,
                rows: int(n)?,
                hash: int(h)?,
            }),
            _ => None,
        })
        .collect()
}

/// Keeps a fingerprint job's days.
pub async fn store_fingerprints(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    run: uuid::Uuid,
    dataset: &str,
    cut: NaiveDate,
    days: &[DayPrint],
) -> Result<(), sqlx::Error> {
    for d in days {
        sqlx::query(
            "INSERT INTO quality.load_fingerprints (run, dataset, cut, day, row_count, fingerprint) \
             VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT (run, day) DO NOTHING",
        )
        .bind(run)
        .bind(dataset)
        .bind(cut)
        .bind(d.day)
        .bind(d.rows)
        .bind(d.hash)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

/// The days of `[first, until)` whose fingerprint `now` differs from
/// `before`, which covered `seen` (its window): changed rows, rows added
/// (to an empty day too) or the day emptied, with their rows before and
/// after. A day `before` did not cover is not a correction: its rows were
/// never loaded by it.
pub fn changed_days(
    (before, seen): (&[DayPrint], (NaiveDate, NaiveDate)),
    now: &[DayPrint],
    (first, until): (NaiveDate, NaiveDate),
) -> Vec<(NaiveDate, i64, i64)> {
    use std::collections::BTreeMap;
    let index = |v: &[DayPrint]| -> BTreeMap<NaiveDate, (i64, i64)> {
        v.iter().map(|d| (d.day, (d.rows, d.hash))).collect()
    };
    let (b, n) = (index(before), index(now));
    let mut out = Vec::new();
    let mut day = first.max(seen.0);
    while day < until.min(seen.1) {
        let old = b.get(&day).copied().unwrap_or((0, 0));
        let new = n.get(&day).copied().unwrap_or((0, 0));
        if old != new {
            out.push((day, old.0, new.0));
        }
        day = day.succ_opt().unwrap_or(until);
    }
    out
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
            corrections: crate::mapping::Corrections::Reversal,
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
    fn a_files_load_owns_its_cut_s_day_so_the_next_cut_reads_it() {
        let i = inc(30, 0, None);
        // The first cut reads the whole window, through its own day.
        let first = files_range(d("2026-12-21"), &i, &[]);
        assert_eq!(first, (d("2026-11-21"), d("2026-12-22")));
        let loaded = [Loaded {
            cut: d("2026-12-21"),
            load: Some("a".into()),
            first: first.0,
            until: first.1,
        }];
        // The next day's cut reads from there: its own day only.
        let second = files_range(d("2026-12-22"), &i, &loaded);
        assert_eq!(second, (d("2026-12-22"), d("2026-12-23")));
        // Nor an overlap nor a reload claims the days already loaded.
        let again = inc(30, 3, Some(ReloadEvery::Weekly));
        assert_eq!(
            files_range(d("2026-12-22"), &again, &loaded),
            (d("2026-12-22"), d("2026-12-23"))
        );
        let both = [
            loaded[0].clone(),
            l("2026-12-22", "b", "2026-12-22", "2026-12-23"),
        ];
        // The day the first cut's file held is read from its load.
        assert_eq!(
            pieces(d("2026-12-22"), 30, &both),
            vec![l("2026-12-21", "a", "2026-11-22", "2026-12-22")]
        );
        assert_eq!(
            pieces(d("2026-12-23"), 30, &both),
            vec![
                l("2026-12-21", "a", "2026-11-23", "2026-12-22"),
                l("2026-12-22", "b", "2026-12-22", "2026-12-23"),
            ]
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
    fn a_day_whose_fingerprint_changed_is_read_again() {
        let p = |day: &str, rows: i64, hash: i64| DayPrint {
            day: d(day),
            rows,
            hash,
        };
        let before = [
            p("2026-03-13", 5, 11),
            p("2026-03-14", 3, 22),
            p("2026-03-15", 2, 33),
        ];
        let now = [
            p("2026-03-13", 5, 11), // unchanged
            p("2026-03-14", 3, 99), // a value corrected
            // 03-15 emptied; 03-16 was empty and got a row.
            p("2026-03-16", 1, 44),
            p("2026-03-20", 1, 55), // after what the earlier load saw
        ];
        let seen = (d("2026-03-10"), d("2026-03-17"));
        assert_eq!(
            changed_days((&before, seen), &now, (d("2026-03-01"), d("2026-03-30"))),
            vec![
                (d("2026-03-14"), 3, 3),
                (d("2026-03-15"), 2, 0),
                (d("2026-03-16"), 0, 1)
            ]
        );
        // Only the days asked.
        assert_eq!(
            changed_days((&before, seen), &now, (d("2026-03-15"), d("2026-03-16"))).len(),
            1
        );
    }

    #[test]
    fn a_fingerprints_rows_are_its_days() {
        use serde_json::json;
        let rows = vec![vec![json!("2026-03-14"), json!(3), json!("-42")]];
        assert_eq!(
            fingerprints_from_rows(&rows),
            Some(vec![DayPrint {
                day: d("2026-03-14"),
                rows: 3,
                hash: -42
            }])
        );
        assert_eq!(fingerprints_from_rows(&[vec![json!("x")]]), None);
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

//! A keyed load's loads (decision 0109): `upsert` and `cdc`.
//!
//! Each extraction of a keyed dataset reads either the whole table (or its
//! window), or only what changed since the last accepted load: the rows
//! whose `field` moved since then, less the overlap (`upsert`), or the
//! changes the source's change log recorded after its version (`cdc`). A
//! cut is read by key across the accepted loads from the last whole one:
//! each key's row from the newest load that holds it, none when that is a
//! deletion. Bronze and silver stay append-only, one load per
//! `(cut, _load)` (decision 0090, point 5).
//!
//! What each extraction read is recorded: an `upsert`'s days in
//! `quality.load_ranges`, a `cdc`'s versions in `quality.load_versions`; a
//! load with neither (or a `cdc` one with no `from_version`) read the whole
//! table.

use chrono::{Datelike, Days, NaiveDate};
use sqlx::PgPool;

use crate::job_inputs::ACCEPTED_LOAD;
use crate::mapping::{Keyed, LoadStrategy, ReloadEvery};

/// The id of a `fingerprint` job's read of a `cdc` source's version
/// (quality-jobs' `SOURCE_VERSION`).
pub const SOURCE_VERSION: &str = "source_version";

/// The most loads a keyed cut is read across: past it, the next
/// extraction reads the whole table again.
pub const MAX_CHAIN: usize = 60;

/// An accepted load of a keyed dataset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyedLoad {
    pub cut: NaiveDate,
    pub load: Option<String>,
    /// It read the whole table (or window).
    pub whole: bool,
    /// An `upsert`'s day its read ended at (left out): its cut.
    pub until: NaiveDate,
    /// A `cdc`'s last version read.
    pub to_version: Option<i64>,
}

/// What a cut's `fingerprint` job read of a `cdc` source, or of an
/// `upsert`'s version column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourceVersion {
    pub current: i64,
    /// The oldest version changes are still kept after; `None`: change
    /// tracking is off.
    pub min_valid: Option<i64>,
}

/// What the next extraction of a keyed dataset reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyedRead {
    /// The whole table, or its window; a `cdc` one records `to`.
    Whole { to: Option<i64> },
    /// An `upsert`'s rows whose field is from `from` to the cut.
    Since { from: NaiveDate },
    /// A `cdc`'s changes after `from` up to `to`, included.
    Changes { from: i64, to: i64 },
}

/// Why a keyed extraction cannot be compiled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyedRefused {
    /// A `cdc` cut, or an `upsert` by version, has no `fingerprint` job's
    /// version to read up to.
    NoVersion,
    /// The source's table does not track its changes.
    NotTracked,
}

/// What `cut`'s extraction reads, from the accepted loads of earlier cuts
/// (`previous`) and, for `cdc` or an `upsert` by version, the source's
/// version read before it (the next `Changes` read `(from, to]` for `cdc`,
/// `[from, to)` for an `upsert`'s version): the
/// whole table on a first load, on the first cut of a reload's period,
/// past [`MAX_CHAIN`] loads, or when the source no longer keeps the changes
/// after the last load's version; else only what changed.
pub fn next_read(
    cut: NaiveDate,
    keyed: &Keyed<'_>,
    previous: &[KeyedLoad],
    version: Option<SourceVersion>,
) -> Result<KeyedRead, KeyedRefused> {
    let to = match reads_by_version(keyed) {
        true => {
            let v = version.ok_or(KeyedRefused::NoVersion)?;
            if v.min_valid.is_none() {
                return Err(KeyedRefused::NotTracked);
            }
            Some(v)
        }
        _ => None,
    };
    let whole = Ok(KeyedRead::Whole {
        to: to.map(|v| v.current),
    });
    let mut earlier: Vec<&KeyedLoad> = previous.iter().filter(|l| l.cut < cut).collect();
    earlier.sort_by_key(|l| l.cut);
    let Some(last) = earlier.last() else {
        return whole;
    };
    let same_period = |l: &&KeyedLoad| match keyed.reload {
        Some(ReloadEvery::Weekly) => l.cut.iso_week() == cut.iso_week(),
        Some(ReloadEvery::Monthly) => (l.cut.year(), l.cut.month()) == (cut.year(), cut.month()),
        None => true,
    };
    if !earlier.iter().any(same_period) || chain(&earlier).len() >= MAX_CHAIN {
        return whole;
    }
    match to {
        Some(v) => match last.to_version {
            Some(from) if v.min_valid.is_some_and(|m| m <= from) && from <= v.current => {
                Ok(KeyedRead::Changes {
                    from,
                    to: v.current,
                })
            }
            _ => whole,
        },
        _ => {
            let from = last
                .until
                .checked_sub_days(Days::new(keyed.overlap_days.into()))
                .unwrap_or(last.until);
            Ok(KeyedRead::Since { from })
        }
    }
}

/// It reads between two versions of its source: `cdc` (the change log's)
/// or an `upsert` by a version column (its counter's).
pub fn reads_by_version(keyed: &Keyed<'_>) -> bool {
    keyed.strategy == LoadStrategy::Cdc || keyed.version.is_some()
}

/// What `cut`'s extraction of `dataset` reads ([`next_read`]), from its
/// accepted loads and, when it reads by version (`cdc`, an `upsert` by
/// version), the version the cut's `fingerprint` job read of its source.
pub async fn planned_read(
    pool: &PgPool,
    dataset: &str,
    cut: NaiveDate,
    keyed: &Keyed<'_>,
) -> Result<Result<KeyedRead, KeyedRefused>, sqlx::Error> {
    let previous = loaded(pool, dataset, cut).await?;
    let version = if reads_by_version(keyed) {
        source_version(pool, dataset, cut).await?
    } else {
        None
    };
    Ok(next_read(cut, keyed, &previous, version))
}

/// The loads a cut is read across, oldest first: from the last whole one
/// of `loads` (sorted by cut), or every one if none is.
pub fn chain<L: std::borrow::Borrow<KeyedLoad>>(loads: &[L]) -> &[L] {
    let start = loads.iter().rposition(|l| l.borrow().whole).unwrap_or(0);
    &loads[start..]
}

/// The accepted load of each of `dataset`'s cuts up to `cut` (included),
/// oldest first, with what it read.
pub async fn loaded(
    pool: &PgPool,
    dataset: &str,
    cut: NaiveDate,
) -> Result<Vec<KeyedLoad>, sqlx::Error> {
    let sql = format!(
        "SELECT c.cut, a.load, \
                NOT EXISTS (SELECT 1 FROM quality.load_ranges r WHERE r.run::text = a.load) \
                AND coalesce((SELECT v.from_version IS NULL FROM quality.load_versions v \
                               WHERE v.run::text = a.load), true), \
                (SELECT v.to_version FROM quality.load_versions v WHERE v.run::text = a.load) \
           FROM quality.cuts c \
          CROSS JOIN LATERAL (SELECT {ACCEPTED_LOAD} AS load) a \
          WHERE c.dataset = $1 AND c.cut <= $2 AND a.load IS NOT NULL \
          ORDER BY c.cut DESC LIMIT $3"
    );
    let mut rows: Vec<(NaiveDate, Option<String>, bool, Option<i64>)> = sqlx::query_as(&sql)
        .bind(dataset)
        .bind(cut)
        .bind(i64::try_from(MAX_CHAIN * 2).unwrap_or(i64::MAX))
        .fetch_all(pool)
        .await?;
    rows.reverse();
    Ok(rows
        .into_iter()
        .map(|(c, load, whole, to_version)| KeyedLoad {
            cut: c,
            load,
            whole,
            until: c,
            to_version,
        })
        .collect())
}

/// The version `dataset`'s source had when `cut`'s latest done
/// `fingerprint` job read it.
pub async fn source_version(
    pool: &PgPool,
    dataset: &str,
    cut: NaiveDate,
) -> Result<Option<SourceVersion>, sqlx::Error> {
    let row: Option<(i64, Option<i64>)> = sqlx::query_as(
        "SELECT v.current_version, v.min_valid FROM quality.source_versions v \
           JOIN quality.job_reports r ON r.run = v.run::text AND r.state = 'done' \
          WHERE v.dataset = $1 AND v.cut = $2 \
          ORDER BY r.received_at DESC LIMIT 1",
    )
    .bind(dataset)
    .bind(cut)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(current, min_valid)| SourceVersion { current, min_valid }))
}

/// Keeps what a `fingerprint` job read of a `cdc` source.
pub async fn store_source_version(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    run: uuid::Uuid,
    (dataset, cut): (&str, NaiveDate),
    v: SourceVersion,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO quality.source_versions (run, dataset, cut, current_version, min_valid) \
         VALUES ($1, $2, $3, $4, $5) ON CONFLICT (run) DO NOTHING",
    )
    .bind(run)
    .bind(dataset)
    .bind(cut)
    .bind(v.current)
    .bind(v.min_valid)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// A source version's row (`current_version`, `min_valid`); `None` when it
/// is not that shape.
pub fn source_version_from_rows(rows: &[Vec<serde_json::Value>]) -> Option<SourceVersion> {
    let int = |v: &serde_json::Value| v.as_i64().or_else(|| v.as_str()?.parse().ok());
    match rows {
        [r] => match r.as_slice() {
            [c, m] => Some(SourceVersion {
                current: int(c)?,
                min_valid: if m.is_null() { None } else { Some(int(m)?) },
            }),
            _ => None,
        },
        _ => None,
    }
}

/// Records what the extraction `run` of `dataset`'s `cut` reads, replacing
/// what an earlier compile of the run recorded: an `upsert`'s days, a
/// `cdc`'s versions; nothing for a whole read but its version.
pub async fn record(
    pool: &PgPool,
    run: uuid::Uuid,
    (dataset, cut): (&str, NaiveDate),
    read: KeyedRead,
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    for table in ["quality.load_ranges", "quality.load_versions"] {
        sqlx::query(&format!("DELETE FROM {table} WHERE run = $1"))
            .bind(run)
            .execute(&mut *tx)
            .await?;
    }
    let versions = match read {
        KeyedRead::Since { from } => {
            sqlx::query(
                "INSERT INTO quality.load_ranges (run, dataset, cut, first, until) \
                 VALUES ($1, $2, $3, $4, $5)",
            )
            .bind(run)
            .bind(dataset)
            .bind(cut)
            .bind(from)
            .bind(cut)
            .execute(&mut *tx)
            .await?;
            None
        }
        KeyedRead::Whole { to } => to.map(|to| (None, to)),
        KeyedRead::Changes { from, to } => Some((Some(from), to)),
    };
    if let Some((from, to)) = versions {
        sqlx::query(
            "INSERT INTO quality.load_versions (run, dataset, cut, from_version, to_version) \
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(run)
        .bind(dataset)
        .bind(cut)
        .bind(from)
        .bind(to)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}

/// A PostgreSQL WAL position in bytes as PostgreSQL writes it (`X/Y`).
pub fn lsn(bytes: i64) -> String {
    let b = u64::try_from(bytes).unwrap_or(0);
    format!("{:X}/{:X}", b >> 32, b & 0xFFFF_FFFF)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }

    fn keyed(strategy: LoadStrategy, reload: Option<ReloadEvery>) -> Keyed<'static> {
        Keyed {
            strategy,
            key: vec![("Id", "id")],
            changed: (strategy == LoadStrategy::Upsert).then_some(("Changed", "changed")),
            version: None,
            overlap_days: 2,
            reload,
        }
    }

    fn l(cut: &str, whole: bool, to_version: Option<i64>) -> KeyedLoad {
        KeyedLoad {
            cut: d(cut),
            load: Some(format!("load-{cut}")),
            whole,
            until: d(cut),
            to_version,
        }
    }

    #[test]
    fn an_upsert_reads_since_its_last_load_less_the_overlap() {
        let k = keyed(LoadStrategy::Upsert, None);
        assert_eq!(
            next_read(d("2026-12-07"), &k, &[], None),
            Ok(KeyedRead::Whole { to: None })
        );
        let prev = [l("2026-11-30", true, None)];
        assert_eq!(
            next_read(d("2026-12-07"), &k, &prev, None),
            Ok(KeyedRead::Since {
                from: d("2026-11-28")
            })
        );
        // The cut itself re-read is not a previous load.
        let again = [l("2026-11-30", true, None), l("2026-12-07", false, None)];
        assert_eq!(
            next_read(d("2026-12-07"), &k, &again, None),
            Ok(KeyedRead::Since {
                from: d("2026-11-28")
            })
        );
        let monthly = keyed(LoadStrategy::Upsert, Some(ReloadEvery::Monthly));
        assert_eq!(
            next_read(d("2026-12-07"), &monthly, &prev, None),
            Ok(KeyedRead::Whole { to: None })
        );
    }

    #[test]
    fn a_cdc_reads_the_changes_the_source_still_keeps() {
        let k = keyed(LoadStrategy::Cdc, None);
        let v = |current, min_valid| Some(SourceVersion { current, min_valid });
        assert_eq!(
            next_read(d("2026-12-07"), &k, &[], None),
            Err(KeyedRefused::NoVersion)
        );
        assert_eq!(
            next_read(d("2026-12-07"), &k, &[], v(9, None)),
            Err(KeyedRefused::NotTracked)
        );
        assert_eq!(
            next_read(d("2026-12-07"), &k, &[], v(9, Some(0))),
            Ok(KeyedRead::Whole { to: Some(9) })
        );
        let prev = [l("2026-11-30", true, Some(5))];
        assert_eq!(
            next_read(d("2026-12-07"), &k, &prev, v(9, Some(3))),
            Ok(KeyedRead::Changes { from: 5, to: 9 })
        );
        // The source dropped changes the last load had not read.
        assert_eq!(
            next_read(d("2026-12-07"), &k, &prev, v(9, Some(6))),
            Ok(KeyedRead::Whole { to: Some(9) })
        );
        // A last load with no version (a snapshot before cdc): whole.
        let snapshot = [l("2026-11-30", true, None)];
        assert_eq!(
            next_read(d("2026-12-07"), &k, &snapshot, v(9, Some(0))),
            Ok(KeyedRead::Whole { to: Some(9) })
        );
    }

    #[test]
    fn an_upsert_by_version_reads_between_two_versions() {
        let k = Keyed {
            changed: None,
            version: Some("rv"),
            ..keyed(LoadStrategy::Upsert, None)
        };
        let v = Some(SourceVersion {
            current: 900,
            min_valid: Some(0),
        });
        assert_eq!(
            next_read(d("2026-12-07"), &k, &[], None),
            Err(KeyedRefused::NoVersion)
        );
        assert_eq!(
            next_read(d("2026-12-07"), &k, &[], v),
            Ok(KeyedRead::Whole { to: Some(900) })
        );
        let prev = [l("2026-11-30", true, Some(700))];
        assert_eq!(
            next_read(d("2026-12-07"), &k, &prev, v),
            Ok(KeyedRead::Changes { from: 700, to: 900 })
        );
    }

    #[test]
    fn a_cut_is_read_from_the_last_whole_load_and_a_long_chain_reloads() {
        let loads = [
            l("2026-11-02", true, None),
            l("2026-11-09", false, None),
            l("2026-11-16", true, None),
            l("2026-11-23", false, None),
            l("2026-11-30", false, None),
        ];
        let c = chain(&loads);
        assert_eq!(
            c.iter().map(|l| l.cut).collect::<Vec<_>>(),
            [d("2026-11-16"), d("2026-11-23"), d("2026-11-30")]
        );
        let mut long = vec![l("2025-01-01", true, None)];
        let mut day = d("2025-01-02");
        while long.len() < MAX_CHAIN {
            long.push(KeyedLoad {
                cut: day,
                whole: false,
                ..l("2025-01-01", false, None)
            });
            day = day.succ_opt().unwrap();
        }
        let k = keyed(LoadStrategy::Upsert, None);
        assert_eq!(
            next_read(day, &k, &long, None),
            Ok(KeyedRead::Whole { to: None })
        );
        assert_eq!(lsn(0x16_B374_D848), "16/B374D848");
    }
}

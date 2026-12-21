//! A files dataset's `convert` step (decision 0114, points 6, 9 and 10):
//! which landed files the cut reads, and what it recorded of them. The
//! choice is pure ([`choose`] over [`quality_files::files_for_cut`]); the
//! store functions are the shell, and [`crate::files_convert_run`] runs
//! the step.
//!
//! What the step writes (all names, counts and keys, never a value):
//!
//! | Table | Row |
//! |---|---|
//! | `quality.file_conversions` | each file converted under a layout, once by content and layout |
//! | `quality.file_picks` | the files the cut reads, chosen again by each run of the cut |
//! | `quality.job_bundles`, `quality.job_reports` | the step's run and how it ended, read as any step's when a cut fails |

use chrono::{DateTime, NaiveDate, Utc};
use chrono_tz::Tz;
use quality_files::{Arrived, LoadStrategy, Loaded, Mismatch, NamePattern, Pick};
use serde_json::{json, Value};
use sqlx::PgPool;

use crate::mapping::Mapping;

/// The step's kind, as the cut's chain names it.
pub use crate::source_kind::CONVERT as KIND;

/// Why a `convert` failed: the class the orchestrator keeps and the line
/// the cut's failure shows (names only).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failed {
    pub class: String,
    pub message: String,
}

impl Failed {
    #[must_use]
    pub fn new(class: &str, message: impl Into<String>) -> Self {
        Self {
            class: class.to_owned(),
            message: message.into(),
        }
    }
}

/// `mapping`'s load as a files cut reads it.
#[must_use]
pub fn strategy(mapping: &Mapping) -> LoadStrategy {
    use crate::mapping::LoadStrategy as S;
    match mapping.strategy() {
        S::Snapshot => LoadStrategy::Snapshot,
        S::Replace => LoadStrategy::Replace,
        S::Incremental => LoadStrategy::Incremental,
        S::Upsert => LoadStrategy::Upsert,
        S::Cdc => LoadStrategy::Cdc,
    }
}

/// The window's first day, on the files' dates (point 10).
#[must_use]
pub fn window_first(mapping: &Mapping, cut: NaiveDate) -> Option<NaiveDate> {
    let days = mapping.from.as_ref()?.value.window.as_ref()?.days;
    cut.checked_sub_days(chrono::Days::new(days.into()))
}

/// A landed file of the part's folder, as `quality.source_files` keeps it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Landing {
    pub name: String,
    pub sha256: String,
    pub seq: i64,
    pub landed_at: DateTime<Utc>,
}

/// The folder's files the part's series reads, dated (by the pattern's
/// date, else the arrival in `tz`). No pattern: every file of the folder.
#[must_use]
pub fn arrived(pattern: Option<&str>, landed: &[Landing], tz: Tz) -> Vec<Arrived> {
    let pattern = pattern
        .filter(|p| !p.trim().is_empty())
        .and_then(NamePattern::parse);
    landed
        .iter()
        .filter(|l| pattern.as_ref().is_none_or(|p| p.read(&l.name).is_some()))
        .map(|l| Arrived {
            name: l.name.clone(),
            sha256: l.sha256.clone(),
            date: quality_files::dated(pattern.as_ref(), &l.name, l.landed_at, tz),
            seq: u64::try_from(l.seq).unwrap_or(0),
        })
        .collect()
}

/// The files `cut` reads, or why it reads none.
pub fn choose(
    mapping: &Mapping,
    arrived: &[Arrived],
    loaded: &[Loaded],
    cut: NaiveDate,
) -> Result<Pick, Failed> {
    let pick = quality_files::files_for_cut(
        strategy(mapping),
        arrived,
        loaded,
        cut,
        window_first(mapping, cut),
    )
    .map_err(|e| Failed::new(e.code(), "a files source has no change log"))?;
    if pick.files.is_empty() && strategy(mapping) != LoadStrategy::Incremental {
        return Err(Failed::new(
            quality_files::LayoutCode::FileNotArrived.code(),
            format!("no file of the series is dated on or before {cut}"),
        ));
    }
    Ok(pick)
}

/// A file that no longer matches its part's layout, said with names only.
#[must_use]
pub fn mismatch(file: &str, m: &Mismatch) -> Failed {
    let mut message = format!("file {file}: {}", m.code.code());
    if let Some(item) = m.item {
        message.push_str(&format!(" ({item})"));
    }
    if !m.columns.is_empty() {
        message.push_str(&format!(": {}", m.columns.join(", ")));
    }
    Failed::new(m.code.code(), message)
}

/// A file's rejects by column and reason, as its conversion's tally keeps
/// them: `[{column, reason, rows}]`, `column` null for a row-wide reason.
#[must_use]
pub fn reasons(counts: &quality_files_parquet::RejectCounts) -> Value {
    counts
        .iter()
        .map(|((column, reason), rows)| json!({ "column": column, "reason": reason, "rows": rows }))
        .collect()
}

/// The platform's time zone, UTC until the core said it.
pub async fn timezone(pool: &PgPool) -> Result<Tz, sqlx::Error> {
    let tz: Option<String> = sqlx::query_scalar("SELECT quality.platform_timezone()")
        .fetch_one(pool)
        .await?;
    Ok(tz.and_then(|t| t.parse().ok()).unwrap_or(Tz::UTC))
}

/// Every arrival in `folder` of `source`.
pub async fn landings(
    pool: &PgPool,
    source: &str,
    folder: &str,
) -> Result<Vec<Landing>, sqlx::Error> {
    let rows: Vec<(String, String, i64, DateTime<Utc>)> = sqlx::query_as(
        "SELECT name, sha256, seq, landed_at FROM quality.source_files
          WHERE source = $1 AND folder = $2 ORDER BY seq",
    )
    .bind(source)
    .bind(folder)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(name, sha256, seq, landed_at)| Landing {
            name,
            sha256,
            seq,
            landed_at,
        })
        .collect())
}

/// What the accepted loads of `dataset`'s cuts before `cut` read: the
/// picks of each cut whose extract ended done.
pub async fn loaded(
    pool: &PgPool,
    dataset: &str,
    cut: NaiveDate,
) -> Result<Vec<Loaded>, sqlx::Error> {
    let rows: Vec<(String, String, NaiveDate)> = sqlx::query_as(
        "SELECT p.name, p.sha256, p.cut FROM quality.file_picks p
          WHERE p.dataset = $1 AND p.cut < $2
            AND EXISTS (SELECT 1 FROM quality.job_bundles b
                          JOIN quality.job_reports r ON r.run = b.run
                         WHERE b.kind = 'extract' AND r.state = 'done'
                           AND b.dataset = p.dataset AND b.cut = p.cut)",
    )
    .bind(dataset)
    .bind(cut)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(name, sha256, cut)| Loaded { name, sha256, cut })
        .collect())
}

/// Where a file's conversion under a layout is, if it was converted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Converted {
    pub key: String,
    pub rejects_key: Option<String>,
    pub tally: Value,
}

/// The part, as the step names it.
#[derive(Debug, Clone, Copy)]
pub struct PartOf<'a> {
    pub source: &'a str,
    pub series: &'a str,
    pub part: &'a str,
    pub fingerprint: &'a str,
}

/// The conversion of `sha256` under the part's layout, if made.
pub async fn conversion(
    pool: &PgPool,
    p: PartOf<'_>,
    sha256: &str,
) -> Result<Option<Converted>, sqlx::Error> {
    let row: Option<(String, Option<String>, Value)> = sqlx::query_as(
        "SELECT key, rejects_key, tally FROM quality.file_conversions
          WHERE source = $1 AND series = $2 AND part = $3 AND sha256 = $4 AND fingerprint = $5",
    )
    .bind(p.source)
    .bind(p.series)
    .bind(p.part)
    .bind(sha256)
    .bind(p.fingerprint)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(key, rejects_key, tally)| Converted {
        key,
        rejects_key,
        tally,
    }))
}

/// Records a file's conversion (a second record of the same is ignored).
pub async fn record_conversion(
    pool: &PgPool,
    p: PartOf<'_>,
    (sha256, name): (&str, &str),
    c: &Converted,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO quality.file_conversions
            (source, series, part, sha256, fingerprint, name, key, rejects_key, tally)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) ON CONFLICT DO NOTHING",
    )
    .bind(p.source)
    .bind(p.series)
    .bind(p.part)
    .bind(sha256)
    .bind(p.fingerprint)
    .bind(name)
    .bind(&c.key)
    .bind(&c.rejects_key)
    .bind(&c.tally)
    .execute(pool)
    .await?;
    Ok(())
}

/// A file the cut reads, converted.
#[derive(Debug, Clone)]
pub struct Picked {
    pub name: String,
    pub sha256: String,
    pub correction: bool,
    pub converted: Converted,
}

/// The cut's picks now: the run's, replacing an earlier run's.
pub async fn record_picks(
    pool: &PgPool,
    (dataset, cut, run): (&str, NaiveDate, &str),
    picks: &[Picked],
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM quality.file_picks WHERE dataset = $1 AND cut = $2")
        .bind(dataset)
        .bind(cut)
        .execute(&mut *tx)
        .await?;
    for p in picks {
        sqlx::query(
            "INSERT INTO quality.file_picks
                (dataset, cut, run, name, sha256, key, rejects_key, correction)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(dataset)
        .bind(cut)
        .bind(run)
        .bind(&p.name)
        .bind(&p.sha256)
        .bind(&p.converted.key)
        .bind(&p.converted.rejects_key)
        .bind(p.correction)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}

/// The step's run and its end, as a runner's report is kept: a failed one
/// names its class and the line the cut's failure shows.
pub async fn record_outcome(
    pool: &PgPool,
    (dataset, cut, run, source): (&str, NaiveDate, &str, &str),
    counts: &Value,
    failed: Option<&Failed>,
) -> Result<(), sqlx::Error> {
    let statement = match failed {
        Some(f) => json!({ "id": KIND, "state": "failed", "message": f.message }),
        None => json!({ "id": KIND, "state": "done" }),
    };
    let report = json!({ "counts": counts, "statements": [statement] });
    let mut tx = pool.begin().await?;
    sqlx::query(
        "INSERT INTO quality.job_bundles (run, kind, dataset, cut, digest, bundle, asked_by, source)
         SELECT $1, $2, $3, $4, '', '', 'converter', $5
          WHERE NOT EXISTS (SELECT 1 FROM quality.job_bundles WHERE run = $1)",
    )
    .bind(run)
    .bind(KIND)
    .bind(dataset)
    .bind(cut)
    .bind(source)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO quality.job_reports (run, state, error_class, report, reported_by)
         VALUES ($1, $2, $3, $4, 'converter')",
    )
    .bind(run)
    .bind(if failed.is_some() { "failed" } else { "done" })
    .bind(failed.map(|f| f.class.as_str()))
    .bind(&report)
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

#[cfg(test)]
mod tests;

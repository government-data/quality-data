//! A files dataset's `convert` step (decision 0114, points 6, 9 and 10, as
//! amended on 2026-12-21): which landed files the cut loads, and what it
//! recorded of them; then which loaded files a cut reads. The choices are
//! pure ([`choose`] over [`quality_files::files_for_cut`],
//! [`quality_files::files_read`]): by landed order and content only, never
//! by a file's date; the store functions are the shell, and
//! [`crate::files_convert_run`] runs the step.
//!
//! What is written (all names, counts and keys, never a value):
//!
//! | Table | Row |
//! |---|---|
//! | `quality.file_conversions` | each file converted under a layout, once by content, layout and name |
//! | `quality.file_picks` | the files the cut's last `convert` run picked, before converting them (`key` once converted) |
//! | `quality.file_loads` | the files each extract read, its run the rows' `_load` ([`record_load`]) |
//! | `quality.job_bundles`, `quality.job_reports` | the step's run and how it ended, read as any step's when a cut fails |

use chrono::{DateTime, NaiveDate, Utc};
use quality_files::{Arrived, FileRead, LoadStrategy, Loaded, Mismatch, NamePattern, Pick, Reload};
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

/// How often `mapping`'s load reads every file again, if it does.
#[must_use]
pub fn reload(mapping: &Mapping) -> Option<Reload> {
    use crate::mapping::ReloadEvery;
    let every = mapping
        .from
        .as_ref()?
        .value
        .load
        .as_ref()?
        .reload
        .as_ref()?
        .every;
    Some(match every {
        ReloadEvery::Weekly => Reload::Weekly,
        ReloadEvery::Monthly => Reload::Monthly,
    })
}

/// A landed file of the part's folder, as `quality.source_files` keeps it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Landing {
    pub name: String,
    pub sha256: String,
    pub seq: i64,
    pub landed_at: DateTime<Utc>,
    /// Gone from its source's bucket (decision 0114, amendment of
    /// 2026-12-22).
    pub gone: bool,
}

/// The folder's files the part's series groups (by its name pattern, the
/// date in it never read here); no pattern: every file of the folder.
#[must_use]
pub fn arrived(pattern: Option<&str>, landed: &[Landing]) -> Vec<Arrived> {
    let pattern = pattern
        .filter(|p| !p.trim().is_empty())
        .and_then(NamePattern::parse);
    landed
        .iter()
        .filter(|l| pattern.as_ref().is_none_or(|p| p.read(&l.name).is_some()))
        .map(|l| Arrived {
            name: l.name.clone(),
            sha256: l.sha256.clone(),
            seq: u64::try_from(l.seq).unwrap_or(0),
        })
        .collect()
}

/// The files `cut` loads, or why it loads none: `snapshot`/`replace` the
/// file landed last, `incremental`/`upsert` every file not loaded yet (all
/// again on a reload's cut).
pub fn choose(
    mapping: &Mapping,
    arrived: &[Arrived],
    loaded: &[Loaded],
    cut: NaiveDate,
) -> Result<Pick, Failed> {
    let strategy = strategy(mapping);
    let reload = strategy.across() && quality_files::reload_due(cut, reload(mapping), loaded);
    let pick = quality_files::files_for_cut(strategy, arrived, loaded, cut, reload)
        .map_err(|e| Failed::new(e.code(), "a files source has no change log"))?;
    if pick.files.is_empty() && !strategy.across() {
        return Err(Failed::new(
            quality_files::LayoutCode::FileNotArrived.code(),
            "no file of the series has landed",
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

/// Every arrival in `folder` of `source`.
pub async fn landings(
    pool: &PgPool,
    source: &str,
    folder: &str,
) -> Result<Vec<Landing>, sqlx::Error> {
    let rows: Vec<(String, String, i64, DateTime<Utc>, bool)> = sqlx::query_as(
        "SELECT name, sha256, seq, landed_at, state = 'gone' FROM quality.source_files
          WHERE source = $1 AND folder = $2 ORDER BY seq",
    )
    .bind(source)
    .bind(folder)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(name, sha256, seq, landed_at, gone)| Landing {
            name,
            sha256,
            seq,
            landed_at,
            gone,
        })
        .collect())
}

/// The files of a part converted under its layout `fingerprint`, by name
/// and content: a file gone from its bucket is still read from them.
pub async fn converted(
    pool: &PgPool,
    source: &str,
    (series, part): (&str, &str),
    fingerprint: &str,
) -> Result<std::collections::BTreeSet<(String, String)>, sqlx::Error> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT name, sha256 FROM quality.file_conversions
          WHERE source = $1 AND series = $2 AND part = $3 AND fingerprint = $4",
    )
    .bind(source)
    .bind(series)
    .bind(part)
    .bind(fingerprint)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

/// The files the accepted loads of `dataset`'s cuts up to `cut`
/// (included) read: each cut's rows of `quality.file_loads` whose load is
/// the cut's accepted one.
pub async fn loaded(
    pool: &PgPool,
    dataset: &str,
    cut: NaiveDate,
) -> Result<Vec<Loaded>, sqlx::Error> {
    let sql = format!(
        "SELECT l.name, l.sha256, l.cut, l.load, l.seq FROM quality.file_loads l
           JOIN quality.cuts c ON c.dataset = l.dataset AND c.cut = l.cut
          WHERE l.dataset = $1 AND l.cut <= $2 AND l.load = {}
          ORDER BY l.cut, l.seq",
        crate::job_inputs::ACCEPTED_LOAD
    );
    let rows: Vec<(String, String, NaiveDate, String, i64)> = sqlx::query_as(&sql)
        .bind(dataset)
        .bind(cut)
        .fetch_all(pool)
        .await?;
    Ok(rows
        .into_iter()
        .map(|(name, sha256, cut, load, seq)| Loaded {
            name,
            sha256,
            cut,
            load,
            seq: u64::try_from(seq).unwrap_or(0),
        })
        .collect())
}

/// The loaded files `dataset`'s cut of `cut` reads, in landed order
/// ([`quality_files::files_read`]).
pub async fn reads(
    pool: &PgPool,
    dataset: &str,
    cut: NaiveDate,
) -> Result<Vec<FileRead>, sqlx::Error> {
    Ok(quality_files::files_read(
        cut,
        &loaded(pool, dataset, cut).await?,
    ))
}

/// Records which files the extract `load` of `dataset`'s cut reads: the
/// cut's picks, all converted (an earlier compile of the same run
/// replaced). The objects' keys of those files and their rejects.
pub async fn record_load(
    pool: &PgPool,
    (dataset, cut, load): (&str, NaiveDate, &str),
) -> Result<Vec<(String, Option<String>)>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM quality.file_loads WHERE load = $1")
        .bind(load)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO quality.file_loads (dataset, cut, load, name, sha256, seq, source)
         SELECT dataset, cut, $3, name, sha256, coalesce(seq, 0), source FROM quality.file_picks
          WHERE dataset = $1 AND cut = $2 AND key IS NOT NULL",
    )
    .bind(dataset)
    .bind(cut)
    .bind(load)
    .execute(&mut *tx)
    .await?;
    let keys: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT key, rejects_key FROM quality.file_picks
          WHERE dataset = $1 AND cut = $2 AND key IS NOT NULL ORDER BY name, sha256",
    )
    .bind(dataset)
    .bind(cut)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(keys)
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

/// The conversion of `sha256` under the part's layout as the file `name`,
/// if made: a conversion is reused by content only under its own name (its
/// rows' `_file` names the file).
pub async fn conversion(
    pool: &PgPool,
    p: PartOf<'_>,
    (sha256, name): (&str, &str),
) -> Result<Option<Converted>, sqlx::Error> {
    let row: Option<(String, Option<String>, Value)> = sqlx::query_as(
        "SELECT key, rejects_key, tally FROM quality.file_conversions
          WHERE source = $1 AND series = $2 AND part = $3 AND sha256 = $4 AND fingerprint = $5
            AND name = $6",
    )
    .bind(p.source)
    .bind(p.series)
    .bind(p.part)
    .bind(sha256)
    .bind(p.fingerprint)
    .bind(name)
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

/// The cut's picks now, the run's, before any is converted (an earlier
/// run's go): a run that fails shows its own files. `source` is the
/// source they came from (none for an empty list).
pub async fn record_picks(
    pool: &PgPool,
    (dataset, cut, run): (&str, NaiveDate, &str),
    source: Option<&str>,
    picks: &[quality_files::Picked],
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
                (dataset, cut, run, name, sha256, seq, correction, source)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8) ON CONFLICT DO NOTHING",
        )
        .bind(dataset)
        .bind(cut)
        .bind(run)
        .bind(&p.name)
        .bind(&p.sha256)
        .bind(i64::try_from(p.seq).unwrap_or(i64::MAX))
        .bind(p.correction)
        .bind(source)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}

/// A picked file converted: where its rows and rejects are.
pub async fn record_converted(
    pool: &PgPool,
    (dataset, cut, run): (&str, NaiveDate, &str),
    (sha256, name): (&str, &str),
    c: &Converted,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE quality.file_picks SET key = $5, rejects_key = $6
          WHERE dataset = $1 AND cut = $2 AND run = $3 AND sha256 = $4 AND name = $7",
    )
    .bind(dataset)
    .bind(cut)
    .bind(run)
    .bind(sha256)
    .bind(&c.key)
    .bind(&c.rejects_key)
    .bind(name)
    .execute(pool)
    .await?;
    Ok(())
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

//! The lake's side of a files source's events (decision 0114, amendment
//! of 2026-12-24), and what an arrival starts:
//!
//! - [`subscribe_all`] (the server's minute loop): the lake's webhook
//!   target to quality (made once, again hourly), and on each data bucket
//!   one rule per prefix of the files sources over it (the core asks the
//!   lake's adapter; it refuses a prefix quality does not claim). What the
//!   adapter was last told is `quality.file_event_buckets`; a bucket no
//!   source reads any more is told none (its rules go).
//! - [`arrived`]: a new file a set cut on arrival takes, matching its
//!   format, queues its datasets' cut (`quality.file_arrival_cuts`);
//!   [`open_due`] opens it once no other file of the drop came for
//!   [`ARRIVAL_WAIT_SECS`].
//! - [`waits_for_file`]: a schedule's fire of a set's dataset with no new
//!   file waits (`425 waits_for_file`) rather than fail.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use quality_files::location::{Location, LOCATION_FOLDER};
use sqlx::PgPool;

use crate::files_events::Worker;
use crate::files_location::Locations;

/// How long a cut on arrival waits for the rest of a drop.
pub const ARRIVAL_WAIT_SECS: i64 = 30;

/// When the target was last made (made again hourly: a lake moved or
/// reinstalled has none).
static TARGET_SET: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);

fn target_due() -> bool {
    TARGET_SET
        .lock()
        .map(|t| t.is_none_or(|at| at.elapsed() > Duration::from_secs(3600)))
        .unwrap_or(true)
}

fn target_made(ok: bool) {
    if let Ok(mut t) = TARGET_SET.lock() {
        *t = ok.then(Instant::now);
    }
}

/// The prefixes each lake bucket's files sources read (a source still
/// waiting for its data bucket left out: not claimed yet).
async fn wanted(pool: &PgPool) -> Result<BTreeMap<String, Vec<String>>, sqlx::Error> {
    let names: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM quality.sources WHERE driver = $1 AND fields->>'location' = 'lake'",
    )
    .bind(crate::source::FILES.id)
    .fetch_all(pool)
    .await?;
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for name in names {
        if crate::files_location::waiting(&name) {
            continue;
        }
        if let Location::Lake { bucket, prefix } =
            crate::files_location::location_of(pool, &name).await?
        {
            let p = out.entry(bucket).or_default();
            if !p.contains(&prefix) {
                p.push(prefix);
            }
        }
    }
    for p in out.values_mut() {
        p.sort();
    }
    Ok(out)
}

/// Brings the lake's rules in line with the files sources (`path`: the
/// receiver's route; `token`: what the lake sends with each event).
pub async fn subscribe_all(
    pool: &PgPool,
    locations: &dyn Locations,
    (path, token): (&str, &str),
) -> Result<(), sqlx::Error> {
    let wanted = wanted(pool).await?;
    let told: Vec<(String, Vec<String>, Option<String>)> =
        sqlx::query_as("SELECT bucket, prefixes, error FROM quality.file_event_buckets")
            .fetch_all(pool)
            .await?;
    let told: BTreeMap<String, (Vec<String>, Option<String>)> =
        told.into_iter().map(|(b, p, e)| (b, (p, e))).collect();
    if wanted.is_empty() && told.is_empty() {
        return Ok(());
    }
    if !wanted.is_empty() && target_due() {
        match locations.events_target(path, token).await {
            Ok(status) => {
                tracing::info!(status, "the lake's file events target is made");
                target_made(true);
            }
            Err(e) => {
                tracing::warn!("the lake's file events target not made: {e}");
                target_made(false);
                return Ok(());
            }
        }
    }
    let buckets: std::collections::BTreeSet<&String> = wanted.keys().chain(told.keys()).collect();
    for bucket in buckets {
        let prefixes = wanted.get(bucket).cloned().unwrap_or_default();
        if told
            .get(bucket)
            .is_some_and(|(p, e)| *p == prefixes && e.is_none())
        {
            continue;
        }
        let error = locations.events_bucket(bucket, &prefixes).await.err();
        match &error {
            None => tracing::info!(
                bucket,
                prefixes = prefixes.len(),
                "the lake tells quality of this bucket's files"
            ),
            Some(e) => tracing::warn!(bucket, "the lake's file events not set: {e}"),
        }
        if prefixes.is_empty() && error.is_none() {
            sqlx::query("DELETE FROM quality.file_event_buckets WHERE bucket = $1")
                .bind(bucket)
                .execute(pool)
                .await?;
            continue;
        }
        sqlx::query(
            "INSERT INTO quality.file_event_buckets (bucket, prefixes, error) VALUES ($1, $2, $3)
             ON CONFLICT (bucket) DO UPDATE
                SET prefixes = EXCLUDED.prefixes, error = EXCLUDED.error, set_at = now()",
        )
        .bind(bucket)
        .bind(&prefixes)
        .bind(&error)
        .execute(pool)
        .await?;
    }
    Ok(())
}

/// Whether the lake tells quality of `source`'s files: `on` (its prefix is
/// set on its bucket), `pending` (not yet, or refused: `error`), none for a
/// source the lake cannot tell (landing, external S3).
pub async fn state_of(
    pool: &PgPool,
    source: &str,
) -> Result<Option<(String, Option<String>)>, sqlx::Error> {
    let Location::Lake { bucket, prefix } =
        crate::files_location::location_of(pool, source).await?
    else {
        return Ok(None);
    };
    let row: Option<(Vec<String>, Option<String>)> =
        sqlx::query_as("SELECT prefixes, error FROM quality.file_event_buckets WHERE bucket = $1")
            .bind(&bucket)
            .fetch_optional(pool)
            .await?;
    Ok(Some(match row {
        Some((p, None)) if p.contains(&prefix) => ("on".into(), None),
        Some((_, error)) => ("pending".into(), error),
        None => ("pending".into(), None),
    }))
}

/// A new file `name` of `source` arrived: the datasets of each set cut on
/// arrival that takes it, and reads it, are queued for a cut.
pub async fn arrived(w: &Worker, source: &str, name: &str) -> Result<(), String> {
    let sets = crate::files_sets::sets(&w.pool, source, None)
        .await
        .map_err(|e| e.to_string())?;
    let on: Vec<_> = sets
        .iter()
        .filter(|s| s.on_arrival == "arrival" && s.rule().takes(LOCATION_FOLDER, name))
        .collect();
    if on.is_empty() {
        return Ok(());
    }
    let Some(catalog) = &w.catalog else {
        return Ok(());
    };
    let mappings = catalog.mappings().await?;
    let checks = crate::files_sets::checks(&w.pool, source, None)
        .await
        .map_err(|e| e.to_string())?;
    let current = crate::files::current(&w.pool, source, LOCATION_FOLDER, name)
        .await
        .map_err(|e| e.to_string())?;
    for s in on {
        let readable = checks
            .get(&(s.series.clone(), s.part.clone()))
            .and_then(|c| {
                c.iter()
                    .find(|c| c.name == name && Some(&c.sha256) == current.as_ref())
            })
            .is_some_and(|c| c.readable().is_some());
        if !readable {
            continue;
        }
        for dataset in crate::files_sets_ops::mapped_by(&mappings, source, (&s.series, &s.part)) {
            sqlx::query(
                "INSERT INTO quality.file_arrival_cuts (dataset, due_at)
                 VALUES ($1, now() + make_interval(secs => $2))
                 ON CONFLICT (dataset) DO UPDATE
                    SET due_at = EXCLUDED.due_at, files = quality.file_arrival_cuts.files + 1",
            )
            .bind(&dataset)
            .bind(ARRIVAL_WAIT_SECS as f64)
            .execute(&w.pool)
            .await
            .map_err(|e| e.to_string())?;
            tracing::info!(
                source,
                dataset,
                file = name,
                "a cut on a file's arrival queued"
            );
        }
    }
    Ok(())
}

/// Opens the cuts on arrival that are due: today's cut (replaced when
/// done or failed); one still running is asked again in a minute.
pub async fn open_due(pool: &PgPool) -> Result<(), sqlx::Error> {
    let due: Vec<(String, i32)> = sqlx::query_as(
        "SELECT dataset, files FROM quality.file_arrival_cuts WHERE due_at <= now() ORDER BY due_at",
    )
    .fetch_all(pool)
    .await?;
    if due.is_empty() {
        return Ok(());
    }
    let timezone = crate::schedule_store::platform_timezone(pool).await?;
    let now = chrono::Utc::now();
    let date = crate::schedule::cut_date(now, &timezone)
        .map_err(|e| sqlx::Error::Protocol(e.to_string()))?;
    for (dataset, files) in due {
        let request = crate::firing::CutRequest {
            dataset: &dataset,
            date,
            rerun: crate::schedule::Rerun::Replace,
            schedule: None,
            requested_by: None,
            due_at: now,
        };
        let mut tx = pool.begin().await?;
        let (outcome, _, _) = crate::firing::open_cut(&mut tx, &request).await?;
        if outcome == crate::firing::Outcome::Blocked {
            sqlx::query(
                "UPDATE quality.file_arrival_cuts SET due_at = now() + interval '1 minute'
                  WHERE dataset = $1",
            )
            .bind(&dataset)
            .execute(&mut *tx)
            .await?;
        } else {
            sqlx::query("DELETE FROM quality.file_arrival_cuts WHERE dataset = $1")
                .bind(&dataset)
                .execute(&mut *tx)
                .await?;
            tracing::info!(dataset, cut = %date, files, "a cut opened on a file's arrival");
        }
        tx.commit().await?;
    }
    Ok(())
}

/// Whether a schedule's fire of `dataset`, which maps `table`
/// (`series.part`) of the files source `source`, waits for a file: no
/// current file the set takes, readable, recorded since the dataset's
/// last done cut opened (none done: any such file). A source that is not
/// a files source, or a table that is not a set, never waits.
pub async fn waits_for_file(
    pool: &PgPool,
    source: &str,
    table: &str,
    dataset: &str,
) -> Result<bool, sqlx::Error> {
    let Some(set) = crate::files_sets::sets(pool, source, None)
        .await?
        .into_iter()
        .find(|s| format!("{}.{}", s.series, s.part).eq_ignore_ascii_case(table))
    else {
        return Ok(false);
    };
    let since: Option<chrono::DateTime<chrono::Utc>> = sqlx::query_scalar(
        "SELECT max(fired_at) FROM quality.cuts WHERE dataset = $1 AND state = 'done'",
    )
    .bind(dataset)
    .fetch_one(pool)
    .await?;
    let files: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT folder, name, sha256 FROM quality.source_files
          WHERE source = $1 AND state = 'current' AND ($2::timestamptz IS NULL OR landed_at > $2)",
    )
    .bind(source)
    .bind(since)
    .fetch_all(pool)
    .await?;
    let checks = crate::files_sets::checks(pool, source, Some((&set.series, &set.part)))
        .await?
        .remove(&(set.series.clone(), set.part.clone()))
        .unwrap_or_default();
    let held = |name: &str, sha: &str| {
        checks
            .iter()
            .any(|c| c.name == name && c.sha256 == sha && c.readable().is_none())
    };
    Ok(!files
        .iter()
        .any(|(folder, name, sha)| set.rule().takes(folder, name) && !held(name, sha)))
}

//! Deleting a files source (decision 0114, the user's ruling of
//! 2026-12-21, after dataset deletion's pattern, decision 0113): refused
//! while a dataset's mapping reads it (as any source), its name typed
//! again, audited. In the deletion's transaction its rows here go: its
//! landed files (`quality.source_files`), layouts, conversions, and the
//! picks and loads of the datasets that once read it; its Trino catalog
//! `src_<source>` is dropped as any source's is. Its objects in the lake,
//! everything under `quality/landing/<source>/` (raw files, converted
//! Parquet, rejects, its Hive metastore), are removed by the server: at
//! once, and again from the minute loop until none is left
//! (`quality.source_deletions`, [`retry_due`]), so a lake that fails half
//! way is resumed, never left behind. A same-named source is refused while
//! one is pending ([`pending`]): a new source starts empty.

use std::sync::Arc;

use serde::Serialize;
use sqlx::{PgPool, Postgres, Transaction};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::files::LANDING;
use crate::files_api::LakeFiles;

/// The most objects one attempt removes.
pub const MAX_PER_TRY: usize = 20_000;

/// The longest wait, in minutes, before a failed removal is tried again.
pub const BACKOFF_MAX_MINUTES: i32 = 60;

/// A files source's objects' prefix in the warehouse.
#[must_use]
pub fn prefix(source: &str) -> String {
    format!("{LANDING}/{source}/")
}

/// What a deletion removed here, counted.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, ToSchema)]
pub struct Forgotten {
    pub files: u64,
    pub layouts: u64,
    pub conversions: u64,
    /// The datasets whose picks and loads of its files went.
    pub datasets: Vec<String>,
}

/// Removes `source`'s files rows in `tx` and records the lake's removal
/// as pending, by `by`.
pub async fn forget(
    tx: &mut Transaction<'static, Postgres>,
    source: &str,
    by: &str,
) -> Result<Forgotten, sqlx::Error> {
    let under = format!("{}%", prefix(source));
    // Only its own picks and loads: another source holding a file of the
    // same name and content keeps its datasets' (rows from before the
    // source was recorded are matched by name and content).
    let of_source = "(t.source = $2 OR (t.source IS NULL AND EXISTS (
                      SELECT 1 FROM quality.source_files f
                       WHERE f.source = $2 AND f.name = t.name AND f.sha256 = t.sha256)))";
    let datasets: Vec<String> = sqlx::query_scalar(&format!(
        "SELECT DISTINCT dataset FROM quality.file_picks t
          WHERE (t.source IS NULL AND t.key LIKE $1) OR {of_source}
         UNION
         SELECT DISTINCT dataset FROM quality.file_loads t WHERE {of_source}
         ORDER BY 1"
    ))
    .bind(&under)
    .bind(source)
    .fetch_all(&mut **tx)
    .await?;
    sqlx::query(&format!(
        "DELETE FROM quality.file_picks t
          WHERE (t.source IS NULL AND t.key LIKE $1) OR {of_source}"
    ))
    .bind(&under)
    .bind(source)
    .execute(&mut **tx)
    .await?;
    sqlx::query(&format!(
        "DELETE FROM quality.file_loads t WHERE {}",
        of_source.replace("$2", "$1")
    ))
    .bind(source)
    .execute(&mut **tx)
    .await?;
    let conversions = sqlx::query("DELETE FROM quality.file_conversions WHERE source = $1")
        .bind(source)
        .execute(&mut **tx)
        .await?
        .rows_affected();
    sqlx::query("DELETE FROM quality.layout_changes WHERE source = $1")
        .bind(source)
        .execute(&mut **tx)
        .await?;
    // A release's layouts stay declared (as its sources do): a source made
    // again under the name takes them again.
    sqlx::query("UPDATE quality.declared_layouts SET applied = NULL WHERE source = $1")
        .bind(source)
        .execute(&mut **tx)
        .await?;
    let layouts = sqlx::query("DELETE FROM quality.source_file_layouts WHERE source = $1")
        .bind(source)
        .execute(&mut **tx)
        .await?
        .rows_affected();
    // Its bucket's listings (a source over a bucket): its files there are
    // never touched, only quality's own records of them.
    sqlx::query("DELETE FROM quality.source_listings WHERE source = $1")
        .bind(source)
        .execute(&mut **tx)
        .await?;
    let files = sqlx::query("DELETE FROM quality.source_files WHERE source = $1")
        .bind(source)
        .execute(&mut **tx)
        .await?
        .rows_affected();
    sqlx::query(
        "INSERT INTO quality.source_deletions (source, driver, prefix, deleted_by)
         VALUES ($1, $2, $3, $4)",
    )
    .bind(source)
    .bind(crate::source::FILES.id)
    .bind(prefix(source))
    .bind(by)
    .execute(&mut **tx)
    .await?;
    Ok(Forgotten {
        files,
        layouts,
        conversions,
        datasets,
    })
}

/// A deletion whose lake objects are not all removed yet.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Pending {
    pub id: Uuid,
    pub source: String,
    pub prefix: String,
    pub objects_removed: i64,
    pub tries: i32,
}

/// `source`'s pending deletion, if any.
pub async fn pending(pool: &PgPool, source: &str) -> Result<Option<Pending>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, source, prefix, objects_removed, tries FROM quality.source_deletions
          WHERE source = $1 AND lake_done_at IS NULL",
    )
    .bind(source)
    .fetch_optional(pool)
    .await
}

/// How a deletion's lake stands after an attempt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct LakeRemoval {
    pub source: String,
    /// `done`: nothing left under its prefix; `pending`: tried again from
    /// the server's minute loop.
    pub lake: String,
    /// Objects removed so far, over every attempt.
    pub objects_removed: i64,
    /// Why the last attempt stopped (no key nor value in it).
    pub error: Option<String>,
}

/// One attempt at emptying `p`'s prefix: every object listed is removed;
/// done once a listing finds none. Recorded either way.
pub async fn empty_lake(
    pool: &PgPool,
    lake: &dyn LakeFiles,
    p: &Pending,
) -> Result<LakeRemoval, sqlx::Error> {
    let mut removed: i64 = 0;
    let outcome: Result<bool, String> = async {
        loop {
            let (keys, _) = lake.list_under(&p.prefix, None).await?;
            if keys.is_empty() {
                return Ok(true);
            }
            for k in &keys {
                // Never outside its own prefix, whatever a listing says.
                if !k.starts_with(&p.prefix) {
                    return Err(format!("a key outside {}", p.prefix));
                }
                lake.delete(k).await?;
                removed += 1;
                if usize::try_from(removed).unwrap_or(usize::MAX) >= MAX_PER_TRY {
                    return Ok(false);
                }
            }
        }
    }
    .await;
    let (done, error) = match outcome {
        Ok(done) => (done, None),
        Err(e) => (false, Some(e)),
    };
    sqlx::query(
        "UPDATE quality.source_deletions
            SET objects_removed = objects_removed + $2, tries = tries + 1,
                last_error = $3,
                lake_done_at = CASE WHEN $4 THEN now() END,
                next_try_at = now() + make_interval(mins => least($5, power(2, least(tries, 6))::int))
          WHERE id = $1",
    )
    .bind(p.id)
    .bind(removed)
    .bind(&error)
    .bind(done)
    .bind(BACKOFF_MAX_MINUTES)
    .execute(pool)
    .await?;
    match &error {
        Some(e) => tracing::warn!(
            source = p.source,
            removed,
            cause = e.as_str(),
            "a deleted files source's lake objects: not all removed, tried again later"
        ),
        None if done => tracing::info!(
            source = p.source,
            removed,
            "a deleted files source's lake objects removed"
        ),
        None => tracing::info!(
            source = p.source,
            removed,
            "a deleted files source's lake objects: more left, tried again later"
        ),
    }
    Ok(LakeRemoval {
        source: p.source.clone(),
        lake: if done { "done" } else { "pending" }.into(),
        objects_removed: p.objects_removed + removed,
        error,
    })
}

/// Every pending deletion due now, tried once each (the server's minute
/// loop).
pub async fn retry_due(
    pool: &PgPool,
    lake: &Arc<dyn LakeFiles>,
) -> Result<Vec<LakeRemoval>, sqlx::Error> {
    let due: Vec<Pending> = sqlx::query_as(
        "SELECT id, source, prefix, objects_removed, tries FROM quality.source_deletions
          WHERE lake_done_at IS NULL AND next_try_at <= now() ORDER BY deleted_at",
    )
    .fetch_all(pool)
    .await?;
    let mut out = Vec::new();
    for p in &due {
        out.push(empty_lake(pool, lake.as_ref(), p).await?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_source_s_prefix_is_its_own_folder_of_the_landing() {
        assert_eq!(prefix("entregas"), "quality/landing/entregas/");
        // `entregas` never takes `entregas_2`'s objects.
        assert!(!"quality/landing/entregas_2/x".starts_with(&prefix("entregas")));
    }
}

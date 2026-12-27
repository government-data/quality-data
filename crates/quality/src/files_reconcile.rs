//! The daily listing of every files source over a bucket (quality decision
//! 0114, amendment of 2026-12-24): the lake's events say at once what
//! arrives, the listing checks that nothing was missed (an event lost, a
//! source over an external store, which sends none). A source whose newest
//! listing is older than a day is listed, one at a time; its new files
//! are then checked against their sets.

use sqlx::PgPool;

use crate::files_location::{refresh, Locations, Opened};

/// How often each source is listed at least.
pub const EVERY_HOURS: i32 = 24;

/// The files sources due for their daily listing: over a bucket, not listed
/// for [`EVERY_HOURS`] (a source never listed included). Oldest first.
pub async fn due(pool: &PgPool) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT s.name FROM quality.sources s
           LEFT JOIN LATERAL (SELECT max(listed_at) AS at FROM quality.source_listings l
                               WHERE l.source = s.name) l ON true
          WHERE s.driver = $1
            AND (l.at IS NULL OR l.at < now() - make_interval(hours => $2))
          ORDER BY l.at NULLS FIRST, s.name",
    )
    .bind(crate::source::FILES.id)
    .bind(EVERY_HOURS)
    .fetch_all(pool)
    .await
}

/// Sources passed over (uploaded here, a location not ready), each with
/// when: asked again an hour later.
pub type Passed = std::collections::HashMap<String, std::time::Instant>;

/// Lists the next source due, when one is (sources uploaded here are not
/// listed: theirs are known as they land). `Some(source)` when one was.
pub async fn list_next(
    pool: &PgPool,
    locations: &dyn Locations,
    passed: &mut Passed,
) -> Result<Option<String>, String> {
    let hour = std::time::Duration::from_secs(3600);
    passed.retain(|_, at| at.elapsed() < hour);
    let due = due(pool).await.map_err(|e| e.to_string())?;
    let Some(source) = due.into_iter().find(|s| !passed.contains_key(s)) else {
        return Ok(None);
    };
    let Ok(Opened::At { location, files }) = locations.open(&source).await else {
        passed.insert(source, std::time::Instant::now());
        return Ok(None);
    };
    let listed = refresh(pool, &source, &location, files.as_ref(), (None, None)).await;
    let listing = match listed {
        Ok(l) => l,
        Err(e) => {
            passed.insert(source, std::time::Instant::now());
            return Err(e);
        }
    };
    tracing::info!(
        source,
        new = listing.new,
        gone = listing.gone,
        "a files source's daily listing"
    );
    crate::files_sets::check_pending(pool, &source, files.as_ref(), None, 500).await?;
    Ok(Some(source))
}

/// The files sources with a verdict another build of the checker took
/// (`matches` or `changed`: a person's stays).
pub async fn stale_checks(pool: &PgPool) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT source FROM quality.file_checks
          WHERE state IN ('matches', 'changed') AND checker <> $1
          ORDER BY source",
    )
    .bind(quality_files::CHECKER)
    .fetch_all(pool)
    .await
}

/// Takes again the verdicts another build of the checker took, a source
/// at a time (up to 500 files each round): after an image changed, a
/// file's verdict follows the new checker without its layout saved again.
pub async fn recheck_stale(
    pool: &PgPool,
    locations: &std::sync::Arc<dyn Locations>,
    lake: &std::sync::Arc<dyn crate::files_api::LakeFiles>,
) -> Result<(), String> {
    for source in stale_checks(pool).await.map_err(|e| e.to_string())? {
        let store = match crate::files_location::raw_store(
            Some(locations),
            Some(lake),
            pool,
            &source,
        )
        .await
        {
            Ok(Some(s)) => s,
            Ok(None) | Err(_) => continue,
        };
        let checked =
            crate::files_sets::check_pending(pool, &source, store.as_ref(), None, 500).await?;
        if checked.checked > 0 {
            tracing::info!(
                source,
                checked = checked.checked,
                changed = checked.changed,
                "a files source's verdicts taken again by this build's checker"
            );
        }
    }
    Ok(())
}

//! A configuration release's layouts kept and applied (decision 0114,
//! amendment of 2026-12-27, ruling 8). Kept on receipt as the release
//! declares them; applied to a files source's saved layouts once their
//! release is applied and the source exists: on landing, on approval, and
//! when the source is saved. A layout already applied with the same
//! fingerprint is left as it is; a different one is saved as a person's
//! save would be (a new version once a file of the set was converted),
//! recorded in `quality.layout_changes` by `configuration:<version>`. The
//! caller audits what it returns.

use sqlx::PgPool;

use crate::files_layouts::ToSave;
use crate::files_layouts_release::DeclaredLayout;

/// What an apply saved: each set's audit resource
/// (`source/<s>/layout/<series>/<part>/v<n>`) and whether it replaced one.
pub type Applied = Vec<(String, bool)>;

/// Who saves a release's layouts.
pub fn by(version: &str) -> String {
    format!("configuration:{version}")
}

/// Keeps the release `version`'s layouts: each part written over what an
/// earlier release declared (its `applied` kept when unchanged).
pub async fn keep(
    pool: &PgPool,
    version: &str,
    layouts: &[DeclaredLayout],
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    for d in layouts {
        sqlx::query(
            "INSERT INTO quality.declared_layouts
                (source, series, part, folder, pattern, layout, fingerprint, version)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
             ON CONFLICT (source, series, part) DO UPDATE
                SET folder = EXCLUDED.folder, pattern = EXCLUDED.pattern,
                    layout = EXCLUDED.layout, version = EXCLUDED.version,
                    declared_at = now(),
                    applied = CASE
                        WHEN quality.declared_layouts.fingerprint = EXCLUDED.fingerprint
                         AND quality.declared_layouts.folder = EXCLUDED.folder
                         AND quality.declared_layouts.pattern IS NOT DISTINCT FROM EXCLUDED.pattern
                        THEN quality.declared_layouts.applied END,
                    fingerprint = EXCLUDED.fingerprint",
        )
        .bind(&d.source)
        .bind(&d.series)
        .bind(&d.part)
        .bind(&d.folder)
        .bind(&d.pattern)
        .bind(sqlx::types::Json(&d.layout))
        .bind(crate::files::layout_fingerprint(&d.layout))
        .bind(version)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}

type Row = (
    String,
    String,
    String,
    String,
    Option<String>,
    sqlx::types::Json<quality_files::Layout>,
    String,
    String,
);

/// Applies the declared layouts not applied yet whose release is applied
/// and whose source is a files source (`only`: that source's alone).
pub async fn apply(pool: &PgPool, only: Option<&str>) -> Result<Applied, sqlx::Error> {
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT d.source, d.series, d.part, d.folder, d.pattern, d.layout, d.fingerprint, d.version
           FROM quality.declared_layouts d
           JOIN quality.configuration_releases r ON r.version = d.version AND r.state = 'applied'
          WHERE d.applied IS DISTINCT FROM d.fingerprint
            AND ($1::text IS NULL OR d.source = $1)
          ORDER BY d.source, d.series, d.part",
    )
    .bind(only)
    .fetch_all(pool)
    .await?;
    let mut out = Vec::new();
    for (source, series, part, folder, pattern, layout, fingerprint, version) in rows {
        if !crate::files_api::is_files_source(pool, &source).await? {
            continue;
        }
        let saved_by = by(&version);
        let mut tx = pool.begin().await?;
        let stored = crate::files_layouts_store::store_tx(
            &mut tx,
            &ToSave {
                source: &source,
                series: &series,
                part: &part,
                folder: &folder,
                pattern: pattern.as_deref(),
                layout: &layout.0,
                detected_from: None,
                saved_by: &saved_by,
            },
        )
        .await?;
        sqlx::query(
            "UPDATE quality.declared_layouts SET applied = $4
              WHERE source = $1 AND series = $2 AND part = $3",
        )
        .bind(&source)
        .bind(&series)
        .bind(&part)
        .bind(&fingerprint)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        tracing::info!(source, series, part, version, "a release's layout saved");
        out.push((
            format!("source/{source}/layout/{series}/{part}/v{}", stored.version),
            stored.replaced,
        ));
    }
    Ok(out)
}

/// Applies them and logs a failure (a release landed or approved is not
/// undone by it; the next apply tries again).
pub async fn apply_logged(pool: &PgPool, only: Option<&str>) -> Applied {
    match apply(pool, only).await {
        Ok(a) => a,
        Err(e) => {
            tracing::warn!("a release's layouts could not be saved: {e}");
            Vec::new()
        }
    }
}

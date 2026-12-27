//! A files source's layout saved (decision 0114, amendment of 2026-12-27,
//! ruling 8): by a person (`files_layouts_api`) or by a configuration
//! release (`files_layouts_declared`), the same way: a changed format a
//! new version once a file of the set was converted, each save recorded in
//! `quality.layout_changes` with the paths it changed.

use sqlx::{Postgres, Transaction};

use crate::files_layouts::ToSave;

/// What a save came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Stored {
    pub version: i32,
    pub replaced: bool,
}

/// The set's newest version, whether a file of it was converted already.
async fn before(
    tx: &mut Transaction<'_, Postgres>,
    (source, series, part): (&str, &str, &str),
) -> Result<(Option<(i32, serde_json::Value, String)>, bool), sqlx::Error> {
    let newest: Option<(i32, serde_json::Value, String)> = sqlx::query_as(
        "SELECT version, layout, fingerprint FROM quality.source_file_layout_versions
          WHERE source = $1 AND series = $2 AND part = $3 ORDER BY version DESC LIMIT 1",
    )
    .bind(source)
    .bind(series)
    .bind(part)
    .fetch_optional(&mut **tx)
    .await?;
    let converted: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM quality.file_conversions
                         WHERE source = $1 AND series = $2 AND part = $3)",
    )
    .bind(source)
    .bind(series)
    .bind(part)
    .fetch_one(&mut **tx)
    .await?;
    Ok((newest, converted))
}

/// The set's table with `layout` as its newest version: its columns and
/// read items, then the columns only older versions have (older files
/// still read them).
fn widened(layout: &quality_files::Layout, older: &serde_json::Value) -> quality_files::Layout {
    let mut out = layout.clone();
    if let Ok(old) = serde_json::from_value::<quality_files::Layout>(older.clone()) {
        for c in old.columns {
            if !out.columns.iter().any(|n| n.name == c.name) {
                out.columns.push(c);
            }
        }
    }
    out
}

/// Saves it and lists the source again, in `tx`; the version it is now
/// and whether it replaced a saved one. Once a file of the set was
/// converted, a changed format is a new version (older files keep theirs,
/// files whose structure changed are judged again); before that, it is the
/// set's only version, as when first saved. The caller audits it.
pub(crate) async fn store_tx(
    tx: &mut Transaction<'_, Postgres>,
    s: &ToSave<'_>,
) -> Result<Stored, sqlx::Error> {
    let set = (s.source, s.series, s.part);
    let (newest, converted) = before(tx, set).await?;
    let after = serde_json::to_value(s.layout).unwrap_or_default();
    let changed = crate::files_layout_diff::changed(newest.as_ref().map(|n| &n.1), &after);
    let fingerprint = crate::files::layout_fingerprint(s.layout);
    let keep = newest.as_ref().filter(|n| converted && n.2 != fingerprint);
    let replaced = crate::files_layouts::save(tx, s).await?;
    let version = if let Some((n, older, _)) = keep {
        let table = widened(s.layout, older);
        let next = n + 1;
        crate::files_sets::add_version(tx, set, next, s.layout, (s.detected_from, s.saved_by))
            .await?;
        sqlx::query(
            "UPDATE quality.source_file_layouts SET layout = $4, fingerprint = $5
              WHERE source = $1 AND series = $2 AND part = $3",
        )
        .bind(s.source)
        .bind(s.series)
        .bind(s.part)
        .bind(sqlx::types::Json(&table))
        .bind(crate::files::layout_fingerprint(&table))
        .execute(&mut **tx)
        .await?;
        sqlx::query(
            "DELETE FROM quality.file_checks
              WHERE source = $1 AND series = $2 AND part = $3 AND state = 'changed'",
        )
        .bind(s.source)
        .bind(s.series)
        .bind(s.part)
        .execute(&mut **tx)
        .await?;
        next
    } else if newest
        .as_ref()
        .is_some_and(|n| converted && n.2 == fingerprint)
    {
        newest.as_ref().map_or(1, |n| n.0)
    } else {
        crate::files_sets::reset_versions(tx, set, s.layout, (s.detected_from, s.saved_by)).await?;
        newest.as_ref().map_or(1, |n| n.0 + 1)
    };
    sqlx::query(
        "INSERT INTO quality.layout_changes
            (source, series, part, version, new_version, changed, saved_by)
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(s.source)
    .bind(s.series)
    .bind(s.part)
    .bind(version)
    .bind(keep.is_some())
    .bind(sqlx::types::Json(&changed))
    .bind(s.saved_by)
    .execute(&mut **tx)
    .await?;
    crate::source_tables::queue(tx, s.source).await?;
    Ok(Stored { version, replaced })
}

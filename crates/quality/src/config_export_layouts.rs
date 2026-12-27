//! A files source's layouts in "Cambios por exportar" (decision 0111,
//! point 6, with decision 0114's amendment of 2026-12-27, ruling 8): a
//! series whose parts saved here differ from what the applied
//! configuration releases declared (another format, folder or name
//! pattern; a part added or gone) is listed as its release file,
//! `catalog/sources/<source>/layouts/<series>.yaml`, and exported with the
//! source's other changes: the release's text before, the export's
//! ([`crate::files_layouts_export::files`]) after.

use std::collections::{BTreeMap, BTreeSet};

use sqlx::PgPool;

use crate::config_export::FileChange;
use crate::files_layouts::Saved;

/// One part as declared or saved: its folder, pattern and format's
/// fingerprint, and the format as written (`plain` from it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    pub folder: String,
    pub pattern: Option<String>,
    pub fingerprint: String,
    pub layout: serde_json::Value,
}

/// Parts by series, then part.
pub type Series = BTreeMap<String, BTreeMap<String, Part>>;

/// Whether two parts read files the same way.
fn same(a: &Part, b: &Part) -> bool {
    a.folder == b.folder && a.pattern == b.pattern && a.fingerprint == b.fingerprint
}

fn file_of(parts: &BTreeMap<String, Part>) -> String {
    let rows: Vec<(String, String, Option<String>, serde_json::Value)> = parts
        .iter()
        .map(|(name, p)| {
            (
                name.clone(),
                p.folder.clone(),
                p.pattern.clone(),
                p.layout.clone(),
            )
        })
        .collect();
    crate::files_layouts_release::write(&rows)
}

/// The series of `source` whose saved parts differ from the declared
/// ones, as release files. Pure.
#[must_use]
pub fn changes(source: &str, declared: &Series, saved: &Series) -> Vec<FileChange> {
    let names: BTreeSet<&String> = declared.keys().chain(saved.keys()).collect();
    let mut out = Vec::new();
    for series in names {
        let (before, after) = (declared.get(series), saved.get(series));
        let differs = match (before, after) {
            (Some(b), Some(a)) => {
                b.len() != a.len() || b.iter().any(|(k, p)| a.get(k).is_none_or(|q| !same(p, q)))
            }
            (None, None) => false,
            _ => true,
        };
        if !differs {
            continue;
        }
        let change = match (before, after) {
            (None, _) => "added",
            (_, None) => "removed",
            _ => "changed",
        };
        out.push(FileChange {
            file: format!("layouts/{series}.yaml"),
            path: crate::files_layouts_release::path(source, series),
            change,
            before: before.map(file_of),
            after: after.map(file_of),
        });
    }
    out
}

/// The saved layouts as [`Series`], each written as it is exported.
#[must_use]
pub fn of_saved(saved: &[Saved]) -> Series {
    let mut out = Series::new();
    for s in saved {
        let layout = serde_json::from_value::<quality_files::Layout>(s.layout.clone())
            .ok()
            .and_then(|l| serde_json::to_value(l).ok())
            .unwrap_or_else(|| s.layout.clone());
        out.entry(s.series.clone()).or_default().insert(
            s.part.clone(),
            Part {
                folder: s.folder.clone(),
                pattern: s.pattern.clone(),
                fingerprint: s.fingerprint.clone(),
                layout,
            },
        );
    }
    out
}

type DeclaredRow = (
    String,
    String,
    String,
    Option<String>,
    serde_json::Value,
    String,
);

/// What the applied releases declared for `source`.
pub async fn declared(pool: &PgPool, source: &str) -> Result<Series, sqlx::Error> {
    let rows: Vec<DeclaredRow> = sqlx::query_as(
        "SELECT d.series, d.part, d.folder, d.pattern, d.layout, d.fingerprint
           FROM quality.declared_layouts d
           JOIN quality.configuration_releases r ON r.version = d.version AND r.state = 'applied'
          WHERE d.source = $1",
    )
    .bind(source)
    .fetch_all(pool)
    .await?;
    let mut out = Series::new();
    for (series, part, folder, pattern, layout, fingerprint) in rows {
        out.entry(series).or_default().insert(
            part,
            Part {
                folder,
                pattern,
                fingerprint,
                layout,
            },
        );
    }
    Ok(out)
}

/// The sources an applied release declared layouts for.
pub async fn sources(pool: &PgPool) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT d.source FROM quality.declared_layouts d
           JOIN quality.configuration_releases r ON r.version = d.version AND r.state = 'applied'
          ORDER BY 1",
    )
    .fetch_all(pool)
    .await
}

/// `source`'s layout changes to export: none unless it is a files source
/// and a release declared its layouts (or carries the source).
pub async fn of_source(pool: &PgPool, source: &str) -> Result<Vec<FileChange>, sqlx::Error> {
    if !crate::files_api::is_files_source(pool, source).await? {
        return Ok(Vec::new());
    }
    let declared = declared(pool, source).await?;
    let saved = of_saved(&crate::files_layouts::saved(pool, source).await?);
    Ok(changes(source, &declared, &saved))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn part(fp: &str) -> Part {
        Part {
            folder: "entregas".into(),
            pattern: None,
            fingerprint: fp.into(),
            layout: json!({ "header": { "value": true, "origin": "confirmed" } }),
        }
    }

    fn series(entries: &[(&str, &str, &str)]) -> Series {
        let mut s = Series::new();
        for (series, p, fp) in entries {
            s.entry((*series).into())
                .or_default()
                .insert((*p).into(), part(fp));
        }
        s
    }

    #[test]
    fn a_series_is_listed_only_when_its_parts_differ() {
        let d = series(&[("ventas", "main", "a"), ("planos", "main", "b")]);
        assert!(changes("s", &d, &d).is_empty());
        let s = series(&[("ventas", "main", "c"), ("nuevos", "main", "x")]);
        let c = changes("s", &d, &s);
        let got: Vec<(&str, &str)> = c.iter().map(|f| (f.path.as_str(), f.change)).collect();
        assert_eq!(
            got,
            [
                ("catalog/sources/s/layouts/nuevos.yaml", "added"),
                ("catalog/sources/s/layouts/planos.yaml", "removed"),
                ("catalog/sources/s/layouts/ventas.yaml", "changed"),
            ]
        );
        let changed = &c[2];
        assert!(changed.before.is_some() && changed.after.is_some());
        assert!(c[0].before.is_none() && c[1].after.is_none());
        // A folder moved is a change too.
        let mut moved = d.clone();
        moved
            .get_mut("ventas")
            .unwrap()
            .get_mut("main")
            .unwrap()
            .folder = "otra".into();
        assert_eq!(changes("s", &d, &moved).len(), 1);
    }
}

//! The map form's documents a configuration release carries (decision
//! 0111): `catalog/dimensions.yaml` (the entity's overrides of the
//! catalog of dimensions) and `catalog/governed.yaml`. Checked with the
//! release, kept by version in `quality.configuration_documents`, and read
//! back from the newest applied release; with none, quality's defaults.

use quality_dimensions::{Catalog, ENTITY_FILE};
use serde::Deserialize;
use sqlx::PgPool;

use crate::governed::{self, Governed};

/// A document of the release: its path and its YAML.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, serde::Serialize)]
pub struct DocumentIn {
    pub path: String,
    pub yaml: String,
}

/// Why the release's documents are refused: `path: reason`; `None` when
/// they hold.
pub fn check(documents: &[DocumentIn]) -> Option<String> {
    let mut seen = std::collections::BTreeSet::new();
    for d in documents {
        if !seen.insert(d.path.as_str()) {
            return Some(format!("{}: twice", d.path));
        }
        let why = match d.path.as_str() {
            ENTITY_FILE => quality_dimensions::load(Some(&d.yaml))
                .err()
                .map(|e| e.to_string()),
            governed::PATH => Governed::parse(&d.yaml).err(),
            _ => Some("not a document the map form reads".into()),
        };
        if let Some(why) = why {
            return Some(format!("{}: {why}", d.path));
        }
    }
    None
}

/// Keeps the release `version`'s documents.
pub async fn keep(
    pool: &PgPool,
    version: &str,
    documents: &[DocumentIn],
) -> Result<(), sqlx::Error> {
    for d in documents {
        sqlx::query(
            "INSERT INTO quality.configuration_documents (version, path, body)
             VALUES ($1, $2, $3)
             ON CONFLICT (version, path) DO UPDATE SET body = EXCLUDED.body",
        )
        .bind(version)
        .bind(&d.path)
        .bind(&d.yaml)
        .execute(pool)
        .await?;
    }
    Ok(())
}

/// `path` as the newest applied release carries it.
async fn newest(pool: &PgPool, path: &str) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT d.body FROM quality.configuration_documents d
           JOIN quality.configuration_releases r ON r.version = d.version
          WHERE d.path = $1 AND r.state = 'applied'
          ORDER BY r.decided_at DESC NULLS LAST, r.received_at DESC LIMIT 1",
    )
    .bind(path)
    .fetch_optional(pool)
    .await
}

/// The catalog of dimensions the form proposes from: quality's defaults
/// with the newest applied release's overrides. A file that no longer
/// loads (it was checked when received) gives the defaults, logged.
pub async fn catalog(pool: &PgPool) -> Result<Catalog, sqlx::Error> {
    let entity = newest(pool, ENTITY_FILE).await?;
    Ok(match quality_dimensions::load(entity.as_deref()) {
        Ok(catalog) => catalog,
        Err(e) => {
            tracing::warn!(error = %e, "the entity's catalog of dimensions does not load: the defaults are used");
            quality_dimensions::defaults()
        }
    })
}

/// What the newest applied release governs; nothing without one.
pub async fn governed(pool: &PgPool) -> Result<Governed, sqlx::Error> {
    let text = newest(pool, governed::PATH).await?;
    Ok(text
        .and_then(|t| Governed::parse(&t).ok())
        .unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(path: &str, yaml: &str) -> DocumentIn {
        DocumentIn {
            path: path.into(),
            yaml: yaml.into(),
        }
    }

    #[test]
    fn documents_are_checked_by_path() {
        assert_eq!(check(&[doc(ENTITY_FILE, "completeness: {}\n")]), None);
        assert!(check(&[doc(ENTITY_FILE, "consistency: { key: {} }\n")]).is_some());
        assert!(check(&[doc("catalog/other.yaml", "")]).is_some());
        assert!(check(&[doc(governed::PATH, "x: 1\n")]).is_some());
        let twice = [doc(ENTITY_FILE, "{}\n"), doc(ENTITY_FILE, "{}\n")];
        assert!(check(&twice).unwrap().ends_with("twice"));
    }
}

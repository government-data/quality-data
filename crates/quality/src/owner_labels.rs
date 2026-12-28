//! The owners' directory and the entity's words for its owners (decision
//! 0112, point 3): which dataset of `main` is the owners' directory, and
//! its labels per language, the defaults (responsable / grupo / registro,
//! owner / group / record) where it gives none or there is no directory.
//!
//! - `GET /quality/owners`: `{directory, labels: {es, en}}` for any person
//!   signed in, which the web reads to name owners in the entity's words;
//! - [`Labels`]: the same, kept a minute, for the campaign e-mails.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};
use serde::Serialize;
use utoipa::{OpenApi, ToSchema};

use crate::catalog::Catalog;
use crate::mapping::{Mapping, OwnerLabels};

/// How long [`Labels`] keeps what it read.
const KEEP: Duration = Duration::from_secs(60);

/// The owners' directory of `main` and its words.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct OwnersOut {
    /// The directory's dataset; none when no mapping declares one.
    pub directory: Option<String>,
    /// Every word in each language, the defaults filled.
    pub labels: OwnerLabels,
}

impl Default for OwnersOut {
    fn default() -> Self {
        Self {
            directory: None,
            labels: OwnerLabels::default().filled(),
        }
    }
}

/// The directory among `mappings` (dataset, YAML): the first, by dataset,
/// that is one (decision 0112: one per installation, the release refuses
/// a second).
pub fn of_mappings<'a>(mappings: impl IntoIterator<Item = (&'a str, &'a str)>) -> OwnersOut {
    let mut found: Vec<(String, Mapping)> = mappings
        .into_iter()
        .filter_map(|(d, yaml)| Mapping::parse(yaml).ok().map(|m| (d.to_string(), m)))
        .filter(|(_, m)| m.is_owners_directory())
        .collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    match found.into_iter().next() {
        Some((dataset, m)) => OwnersOut {
            directory: Some(dataset),
            labels: m.owner_labels(),
        },
        None => OwnersOut::default(),
    }
}

/// `main`'s directory and words, asked of the catalog.
pub async fn current(catalog: &dyn Catalog) -> Result<OwnersOut, String> {
    let mappings = catalog.mappings().await?;
    Ok(of_mappings(
        mappings
            .iter()
            .map(|m| (m.dataset.as_str(), m.yaml.as_str())),
    ))
}

/// The routes.
pub fn routes(catalog: Option<Arc<dyn Catalog>>) -> Router {
    Router::new()
        .route("/quality/owners", get(owners))
        .with_state(Labels::new(catalog))
}

/// The routes' OpenAPI paths and schemas.
#[derive(Debug, OpenApi)]
#[openapi(
    paths(owners),
    components(schemas(OwnersOut, OwnerLabels, crate::mapping::Words)),
    tags((name = "owners", description = "A person's owner link and supervised groups")),
)]
pub struct OwnerLabelsDoc;

/// The owners' directory and the entity's words for owners, groups and
/// records; the defaults without a directory or when the catalog does not
/// answer.
#[utoipa::path(get, path = "/quality/owners", operation_id = "quality_owners", tag = "owners",
    responses((status = 200, body = OwnersOut), (status = 401)))]
async fn owners(State(labels): State<Labels>) -> Json<OwnersOut> {
    Json(labels.get().await)
}

/// `main`'s directory and words, read again at most every [`KEEP`]; the
/// last known (or the defaults) when the catalog does not answer.
#[derive(Clone, Default)]
pub struct Labels {
    catalog: Option<Arc<dyn Catalog>>,
    kept: Arc<Mutex<Option<(Instant, OwnersOut)>>>,
}

impl std::fmt::Debug for Labels {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Labels").finish_non_exhaustive()
    }
}

impl Labels {
    pub fn new(catalog: Option<Arc<dyn Catalog>>) -> Self {
        Self {
            catalog,
            kept: Arc::default(),
        }
    }

    /// Fixed words, for tests and an installation without a catalog.
    pub fn fixed(out: OwnersOut) -> Self {
        Self {
            catalog: None,
            kept: Arc::new(Mutex::new(Some((Instant::now(), out)))),
        }
    }

    pub async fn get(&self) -> OwnersOut {
        let kept = self.kept.lock().ok().and_then(|k| k.clone());
        if let Some((at, out)) = &kept {
            if at.elapsed() < KEEP || self.catalog.is_none() {
                return out.clone();
            }
        }
        let Some(catalog) = &self.catalog else {
            return OwnersOut::default();
        };
        match current(catalog.as_ref()).await {
            Ok(out) => {
                if let Ok(mut k) = self.kept.lock() {
                    *k = Some((Instant::now(), out.clone()));
                }
                out
            }
            Err(e) => {
                tracing::warn!("owners' labels: the catalog: {e}");
                kept.map(|(_, out)| out).unwrap_or_default()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIRECTORY: &str = "dataset: asesores
source: asesores
key: [Code]
owners:
  labels:
    es: { owner: asesor, owners: asesores }
fields:
  Code: { column: code, type: text, roles: [entity] }
  Mail: { column: mail, type: text, roles: [owner_email] }
";

    const OLD: &str = "dataset: advisors
source: advisors
key: [Code]
fields:
  Code: { column: code, type: text }
  Mail: { column: mail, type: text, roles: [advisor_email] }
  Group: { column: grp, type: text, roles: [advisor_office] }
";

    const CLIENTS: &str = "dataset: clients
source: clients
key: [Doc]
fields:
  Doc: { column: doc, type: text }
  Owner: { column: owner, type: text, roles: [dimension, owner] }
";

    #[test]
    fn the_directory_names_its_words_and_the_rest_are_the_defaults() {
        let out = of_mappings([("clients", CLIENTS), ("asesores", DIRECTORY)]);
        assert_eq!(out.directory.as_deref(), Some("asesores"));
        let es = &out.labels.es;
        assert_eq!(es.owner.as_deref(), Some("asesor"));
        assert_eq!(es.owners.as_deref(), Some("asesores"));
        assert_eq!(es.group.as_deref(), Some("grupo"));
        assert_eq!(es.records.as_deref(), Some("registros"));
        assert_eq!(out.labels.en.owner.as_deref(), Some("owner"));
    }

    #[test]
    fn without_a_directory_every_word_is_the_default() {
        let out = of_mappings([("clients", CLIENTS)]);
        assert_eq!(out, OwnersOut::default());
        assert_eq!(out.labels.es.owner.as_deref(), Some("responsable"));
        assert_eq!(out.labels.en.group.as_deref(), Some("group"));
    }

    #[test]
    fn an_old_mapping_with_the_advisors_email_is_the_directory() {
        let out = of_mappings([("advisors", OLD)]);
        assert_eq!(out.directory.as_deref(), Some("advisors"));
        assert_eq!(out.labels.es.owner.as_deref(), Some("responsable"));
        assert_eq!(
            crate::mapping::renamed_roles(OLD),
            ["advisor_email", "advisor_office"]
        );
    }
}

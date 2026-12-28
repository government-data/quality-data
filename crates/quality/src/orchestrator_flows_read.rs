//! Reads the topology quality declares to the orchestrator (decision 0118,
//! [`crate::orchestrator_flows`]): the sources and their other databases'
//! catalogs from PostgreSQL, the datasets and the sources they read from
//! the catalog's mappings, and the datasets their rules read. The rules
//! are compiled again only for a dataset whose mapping changed, or every
//! [`REFERENCES_EVERY`] (a rule's `references:` may change alone).

use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::time::{Duration, Instant};

use sqlx::PgPool;

use crate::catalog::Catalog;
use crate::mapping::Mapping;
use crate::orchestrator_flows::{MappedDataset, Topology};

/// How long the datasets' references are kept before they are read again.
pub const REFERENCES_EVERY: Duration = Duration::from_secs(600);

/// The datasets' references, kept between reads.
#[derive(Debug, Default)]
pub struct References {
    by: HashMap<String, (u64, Vec<String>)>,
    read_at: Option<Instant>,
}

fn hash(text: &str) -> u64 {
    let mut h = DefaultHasher::new();
    text.hash(&mut h);
    h.finish()
}

/// The topology now.
pub async fn read(
    pool: &PgPool,
    catalog: &dyn Catalog,
    refs: &mut References,
) -> Result<Topology, String> {
    let sources: Vec<String> = sqlx::query_scalar("SELECT name FROM quality.sources ORDER BY name")
        .fetch_all(pool)
        .await
        .map_err(|e| e.to_string())?;
    let catalogs: Vec<(String, String)> =
        sqlx::query_as("SELECT key, source FROM quality.source_catalogs")
            .fetch_all(pool)
            .await
            .map_err(|e| e.to_string())?;
    let mappings = catalog.mappings().await?;
    let stale = refs
        .read_at
        .is_none_or(|at| at.elapsed() >= REFERENCES_EVERY);
    if stale {
        refs.read_at = Some(Instant::now());
    }
    let mut datasets = Vec::with_capacity(mappings.len());
    let mut kept = HashMap::with_capacity(mappings.len());
    for m in mappings {
        let source = Mapping::parse(&m.yaml)
            .ok()
            .and_then(|p| p.from.map(|f| f.value.source));
        let h = hash(&m.yaml);
        let references = match refs.by.get(&m.dataset) {
            Some((was, r)) if *was == h && !stale => r.clone(),
            _ => match catalog.snapshot(&m.dataset).await {
                Ok(Some(s)) => crate::cut_order::referenced(&s),
                Ok(None) => Vec::new(),
                Err(e) => {
                    tracing::warn!(dataset = %m.dataset, "its rules' references: {e}");
                    refs.by
                        .get(&m.dataset)
                        .map(|r| r.1.clone())
                        .unwrap_or_default()
                }
            },
        };
        kept.insert(m.dataset.clone(), (h, references.clone()));
        datasets.push(MappedDataset {
            dataset: m.dataset,
            source,
            references,
        });
    }
    refs.by = kept;
    Ok(Topology::new(&sources, &datasets, &catalogs))
}

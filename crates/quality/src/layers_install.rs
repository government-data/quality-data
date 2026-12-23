//! The layers buckets in gold's install (decision 0114, layers per
//! bucket): which buckets the install makes catalogs and gold for, and
//! when a bucket's catalogs are made again.
//!
//! - The core says which buckets are marked for layers and each one's
//!   query-engine key revision (`GET /v1/lake/layers`); the install is due
//!   for the engine, the compiler and that list ([`version`]), so a new
//!   bucket or a rotated key installs again.
//! - A bucket's catalogs are dropped and made again ([`recreate`]) only
//!   when it was not in the last install done, its revision changed, or
//!   the catalogs' settings did (`catalogs`, a digest of them); otherwise
//!   made only when missing, so jobs running on them are left alone.
//! - Its keys reach only the install's run, through the run's secrets
//!   channel ([`LakeLayers::engine_keys`]), asked of the core then and
//!   never kept.

use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A layers bucket as the core lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayersBucket {
    pub bucket: String,
    /// Its query-engine key's revision: a new key, a new revision.
    pub revision: i64,
}

/// A layers bucket's query-engine key.
#[derive(Clone, PartialEq, Eq)]
pub struct EngineKeys {
    pub access_key: String,
    pub secret_key: String,
}

impl fmt::Debug for EngineKeys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EngineKeys").finish_non_exhaustive()
    }
}

/// The core's side: the layers buckets, and a bucket's query-engine key.
#[async_trait::async_trait]
pub trait LakeLayers: Send + Sync {
    /// The buckets marked for layers; empty when the core has none (or
    /// does not know layers yet).
    async fn buckets(&self) -> Result<Vec<LayersBucket>, String>;
    /// `bucket`'s query-engine key.
    async fn engine_keys(&self, bucket: &str) -> Result<EngineKeys, String>;
}

/// The buckets sorted by name, each once (the core's order is not ours).
pub fn sorted(mut layers: Vec<LayersBucket>) -> Vec<LayersBucket> {
    layers.sort_by(|a, b| a.bucket.cmp(&b.bucket));
    layers.dedup_by(|a, b| a.bucket == b.bucket);
    layers
}

/// The install's version: `base` (the engine and the compiler) and, when
/// there are layers buckets, each with its revision.
pub fn version(base: &str, layers: &[LayersBucket], catalogs: &str) -> String {
    if layers.is_empty() {
        return base.to_string();
    }
    let list: Vec<String> = sorted(layers.to_vec())
        .iter()
        .map(|l| format!("{}={}", l.bucket, l.revision))
        .collect();
    format!("{base} layers-{catalogs}:{}", list.join(","))
}

/// The install's parameters' layers: `buckets` and the catalogs' digest.
pub fn parameters(layers: &[LayersBucket], catalogs: &str) -> Value {
    serde_json::json!({ "buckets": sorted(layers.to_vec()), "catalogs": catalogs })
}

/// The layers an install's parameters carry, in their order, and the
/// catalogs' digest; none for an install from before layers.
pub fn of_parameters(p: &Value) -> (Vec<LayersBucket>, String) {
    let buckets = p
        .get("buckets")
        .cloned()
        .and_then(|b| serde_json::from_value(b).ok())
        .unwrap_or_default();
    let catalogs = p["catalogs"].as_str().unwrap_or_default().to_string();
    (buckets, catalogs)
}

/// Each bucket of `now` and whether its catalogs are made again: not in
/// the `last` install done, another revision there, or other catalogs'
/// settings (`catalogs` against the last one's).
pub fn recreate(
    now: &[LayersBucket],
    catalogs: &str,
    last: Option<(&[LayersBucket], &str)>,
) -> Vec<(String, bool)> {
    now.iter()
        .map(|l| {
            let same = last.is_some_and(|(was, was_catalogs)| {
                was_catalogs == catalogs
                    && was
                        .iter()
                        .any(|w| w.bucket == l.bucket && w.revision == l.revision)
            });
            (l.bucket.clone(), !same)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn l(b: &str, r: i64) -> LayersBucket {
        LayersBucket {
            bucket: b.into(),
            revision: r,
        }
    }

    #[test]
    fn the_version_follows_the_buckets_and_their_revisions() {
        assert_eq!(version("e@1/c", &[], "x"), "e@1/c");
        let v = version("e@1/c", &[l("datos-b", 2), l("datos-a", 1)], "x");
        assert_eq!(v, "e@1/c layers-x:datos-a=1,datos-b=2");
        assert_ne!(
            v,
            version("e@1/c", &[l("datos-b", 3), l("datos-a", 1)], "x")
        );
        assert_ne!(
            v,
            version("e@1/c", &[l("datos-b", 2), l("datos-a", 1)], "y")
        );
    }

    #[test]
    fn catalogs_are_made_again_only_when_something_of_theirs_changed() {
        let now = [l("a-1", 1), l("b-1", 2), l("c-1", 1)];
        let was = [l("a-1", 1), l("b-1", 1)];
        assert_eq!(
            recreate(&now, "x", Some((&was, "x"))),
            [
                ("a-1".into(), false),
                ("b-1".into(), true),
                ("c-1".into(), true)
            ]
        );
        assert!(recreate(&now, "y", Some((&was, "x")))
            .iter()
            .all(|(_, r)| *r));
        assert!(recreate(&now, "x", None).iter().all(|(_, r)| *r));
    }

    #[test]
    fn parameters_round_trip_and_old_installs_have_none() {
        let p = parameters(&[l("b-1", 2), l("a-1", 1)], "x");
        let (b, c) = of_parameters(&p);
        assert_eq!(b, [l("a-1", 1), l("b-1", 2)]);
        assert_eq!(c, "x");
        assert_eq!(of_parameters(&serde_json::json!({"version": "v"})).0, []);
    }
}

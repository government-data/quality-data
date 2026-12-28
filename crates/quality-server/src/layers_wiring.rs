//! The layers buckets over the core (decision 0114, layers per bucket):
//! `GET /v1/lake/layers` (`{buckets: [{bucket, revision}]}`; a core
//! without the route has none) and `POST /v1/lake/layers/{bucket}/engine-keys`
//! (`{access_key, secret_key}`), asked only while an install run's
//! secrets are answered.

use std::sync::Arc;

use async_trait::async_trait;
use quality::layers_install::{EngineKeys, LakeLayers, LayersBucket};
use reqwest::Method;
use serde::Deserialize;

use crate::core::{Core, CoreError};

pub(crate) struct CoreLayers(pub(crate) Arc<Core>);

#[derive(Deserialize)]
struct Buckets {
    buckets: Vec<LayersBucket>,
}

#[derive(Deserialize)]
struct Keys {
    access_key: String,
    secret_key: String,
}

#[async_trait]
impl LakeLayers for CoreLayers {
    async fn buckets(&self) -> Result<Vec<LayersBucket>, String> {
        match self.0.get("/v1/lake/layers").await {
            Ok(v) => serde_json::from_value::<Buckets>(v)
                .map(|b| quality::layers_install::sorted(b.buckets))
                .map_err(|_| "the layers buckets: their shape".to_string()),
            // A core from before layers, or one with no lake yet.
            Err(CoreError::Answered(404 | 503, _)) => Ok(Vec::new()),
            Err(e) => Err(format!("the layers buckets: {e}")),
        }
    }

    async fn engine_keys(&self, bucket: &str) -> Result<EngineKeys, String> {
        if quality::layers_bucket::Catalogs::of(Some(bucket)).is_none() {
            return Err("not a layers bucket".into());
        }
        let path = format!("/v1/lake/layers/{bucket}/engine-keys");
        let (_, v) = self
            .0
            .call(Method::POST, &path, None)
            .await
            .map_err(|e| format!("a layers bucket's keys: {e}"))?;
        let k: Keys = serde_json::from_value(v)
            .map_err(|_| "a layers bucket's keys: their shape".to_string())?;
        Ok(EngineKeys {
            access_key: k.access_key,
            secret_key: k.secret_key,
        })
    }
}

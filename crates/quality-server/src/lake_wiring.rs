//! The lake through the core's `/v1/lake` (decision 0107): the warehouse's
//! catalog for the lake's tables and for deleting a dataset
//! ([`quality::lake::TableCatalog`]), and the cuts' manifests, each written
//! once under the module's name ([`quality::manifest::ManifestStore`]).
//! The warehouse is the core's one; a path names it by its namespace,
//! table and key alone.

use std::sync::Arc;

use quality::lake::TableCatalog;
use quality::manifest::ManifestStore;
use reqwest::{Method, StatusCode};

use crate::core::{Core, CoreError};

/// The lake over the core.
pub(crate) struct CoreLake(pub(crate) Arc<Core>);

fn failed(e: CoreError) -> String {
    format!("the lake: {e}")
}

/// `?warehouse=<bucket>` for a layers bucket (decision 0114, layers per
/// bucket), nothing for `qd-lake`: the core's routes default to it.
fn in_warehouse(path: String, warehouse: &str) -> Result<String, String> {
    if warehouse.is_empty() || warehouse == quality::lake::WAREHOUSE {
        return Ok(path);
    }
    if quality::layers_bucket::Catalogs::of(Some(warehouse)).is_none() {
        return Err(format!("not a layers bucket: {warehouse:?}"));
    }
    Ok(format!("{path}?warehouse={warehouse}"))
}

/// A path segment: what the core's routes take as one.
fn segment(s: &str) -> Result<&str, String> {
    if !s.is_empty() && !s.contains('/') && s != "." && s != ".." {
        Ok(s)
    } else {
        Err(format!("not a name of the catalog: {s:?}"))
    }
}

#[async_trait::async_trait]
impl TableCatalog for CoreLake {
    async fn ensure_namespace(&self, warehouse: &str, namespace: &str) -> Result<(), String> {
        let path = in_warehouse(
            format!("/v1/lake/namespaces/{}", segment(namespace)?),
            warehouse,
        )?;
        self.0
            .call(Method::PUT, &path, None)
            .await
            .map(|_| ())
            .map_err(failed)
    }

    async fn tables(&self, warehouse: &str, namespace: &str) -> Result<Vec<String>, String> {
        let path = in_warehouse(
            format!("/v1/lake/namespaces/{}/tables", segment(namespace)?),
            warehouse,
        )?;
        let v = self.0.get(&path).await.map_err(failed)?;
        serde_json::from_value(v["tables"].clone()).map_err(|_| "the lake: a list's shape".into())
    }

    async fn table_prefix(
        &self,
        warehouse: &str,
        namespace: &str,
        table: &str,
    ) -> Result<Option<String>, String> {
        let path = in_warehouse(
            format!(
                "/v1/lake/namespaces/{}/tables/{}",
                segment(namespace)?,
                segment(table)?
            ),
            warehouse,
        )?;
        match self.0.get(&path).await {
            Ok(v) => Ok(v["location"].as_str().map(str::to_string)),
            Err(CoreError::Answered(404, _)) => Ok(None),
            Err(e) => Err(failed(e)),
        }
    }

    async fn drop_table(
        &self,
        warehouse: &str,
        namespace: &str,
        table: &str,
    ) -> Result<bool, String> {
        let path = in_warehouse(
            format!(
                "/v1/lake/namespaces/{}/tables/{}",
                segment(namespace)?,
                segment(table)?
            ),
            warehouse,
        )?;
        match self.0.call(Method::DELETE, &path, None).await {
            Ok(_) => Ok(true),
            Err(CoreError::Answered(404, _)) => Ok(false),
            Err(e) => Err(failed(e)),
        }
    }

    async fn namespaces(&self, warehouse: &str) -> Result<Vec<String>, String> {
        let v = self
            .0
            .get(&in_warehouse("/v1/lake/namespaces".into(), warehouse)?)
            .await
            .map_err(failed)?;
        serde_json::from_value(v["namespaces"].clone())
            .map_err(|_| "the lake: a list's shape".into())
    }

    async fn columns(
        &self,
        warehouse: &str,
        namespace: &str,
        table: &str,
    ) -> Result<Option<Vec<(String, String)>>, String> {
        let path = in_warehouse(
            format!(
                "/v1/lake/namespaces/{}/tables/{}",
                segment(namespace)?,
                segment(table)?
            ),
            warehouse,
        )?;
        match self.0.get(&path).await {
            Ok(v) => serde_json::from_value(v["columns"].clone())
                .map(Some)
                .map_err(|_| "the lake: the columns' shape".into()),
            Err(CoreError::Answered(404, _)) => Ok(None),
            Err(e) => Err(failed(e)),
        }
    }
}

#[async_trait::async_trait]
impl ManifestStore for CoreLake {
    async fn put_once(&self, _warehouse: &str, key: &str, body: Vec<u8>) -> Result<bool, String> {
        let path = format!("/v1/lake/objects/{key}");
        match self.0.bytes(Method::PUT, &path, Some(body)).await {
            Ok((StatusCode::CREATED, _)) => Ok(true),
            Ok((StatusCode::OK, _)) => Ok(false),
            Ok((status, _)) => Err(format!("the lake: {key}: HTTP {}", status.as_u16())),
            Err(e) => Err(failed(e)),
        }
    }

    async fn get(&self, _warehouse: &str, key: &str) -> Result<Option<Vec<u8>>, String> {
        let path = format!("/v1/lake/objects/{key}");
        match self.0.bytes(Method::GET, &path, None).await {
            Ok((StatusCode::OK, bytes)) => Ok(Some(bytes)),
            Ok((StatusCode::NOT_FOUND, _)) => Ok(None),
            Ok((status, _)) => Err(format!("the lake: {key}: HTTP {}", status.as_u16())),
            Err(e) => Err(failed(e)),
        }
    }
}

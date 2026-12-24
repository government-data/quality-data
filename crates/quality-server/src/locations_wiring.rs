//! Where files sources' raw files are read (decision 0114, amendment of
//! 2026-12-22): a data bucket of the lake through the core (claimed per
//! source as `source/<name>`, read-only keys under the claimed prefix), or
//! an S3-compatible store with the source's own access key (sealed as a
//! database's password is) and, when it names one, its CA. Nothing here
//! writes into those buckets. No key nor secret is logged.

use std::sync::Arc;
use std::time::Duration;

use quality::files_api::LakeFiles;
use quality::files_location::{LocationFailure, Locations, Opened, Probe};
use quality::source::Source;
use quality::source_store::Sealer;
use quality_files::location::{Location, ACCESS_KEY, SECRET_KEY};
use quality_store::PgPool;
use reqwest::Method;
use serde_json::json;

use crate::core::Core;
use crate::lake_files_wiring::{classify, LakeObjects};

/// The adapter over the core and the sources' sealed secrets.
pub(crate) struct CoreLocations {
    pub(crate) core: Arc<Core>,
    pub(crate) pool: PgPool,
    pub(crate) sealer: Arc<dyn Sealer>,
}

/// A source's holder name in the core's claims.
fn holder(source: &str) -> String {
    format!("source/{source}")
}

/// A client for an S3-compatible store: the system's CAs and the
/// source's, no machine certificate.
fn store_http(ca: Option<&str>) -> Result<reqwest::Client, LocationFailure> {
    let mut b = reqwest::Client::builder()
        .use_rustls_tls()
        .connect_timeout(Duration::from_secs(10));
    if let Some(ca) = ca {
        let certs = reqwest::Certificate::from_pem_bundle(ca.as_bytes())
            .map_err(|_| LocationFailure::LocationInvalid)?;
        for c in certs {
            b = b.add_root_certificate(c);
        }
    }
    b.build().map_err(|_| LocationFailure::LocationInvalid)
}

impl CoreLocations {
    fn reader(&self, location: &Location, source: &Source) -> Result<Opened, LocationFailure> {
        let files: Arc<dyn LakeFiles> = match location {
            Location::Landing => return Ok(Opened::Landing),
            Location::Lake { bucket, prefix } => {
                Arc::new(LakeObjects::over_data(self.core.clone(), bucket, prefix))
            }
            Location::S3 {
                endpoint,
                region,
                bucket,
                ca,
                ..
            } => {
                let (Some(ak), Some(sk)) = (
                    source.secrets.get(ACCESS_KEY),
                    source.secrets.get(SECRET_KEY),
                ) else {
                    return Err(LocationFailure::LocationInvalid);
                };
                Arc::new(LakeObjects::external(
                    store_http(ca.as_deref())?,
                    (endpoint, region, bucket),
                    (ak, sk),
                ))
            }
        };
        Ok(Opened::At {
            location: location.clone(),
            files,
        })
    }
}

#[async_trait::async_trait]
impl Locations for CoreLocations {
    async fn open(&self, source: &str) -> Result<Opened, LocationFailure> {
        let creds = quality::source_store::credentials(&self.pool, self.sealer.as_ref(), source)
            .await
            .map_err(|_| LocationFailure::LocationInvalid)?;
        let location = creds
            .source
            .location()
            .map_err(|_| LocationFailure::LocationInvalid)?;
        self.reader(&location, &creds.source)
    }

    async fn test(&self, source: &Source) -> Result<Probe, LocationFailure> {
        let mut merged = source.clone();
        if let Ok(saved) =
            quality::source_store::credentials(&self.pool, self.sealer.as_ref(), &source.name).await
        {
            for (k, v) in saved.source.secrets {
                merged.secrets.entry(k).or_insert(v);
            }
        }
        merged.drop_unused_secrets();
        let location = merged
            .location()
            .map_err(|_| LocationFailure::LocationInvalid)?;
        let Some((bucket, prefix)) = location.bucket_prefix() else {
            return Ok(Probe::default());
        };
        // A lake location is read under the source's claim: a test claims
        // for it (its holder's earlier claim replaced) when the source is
        // saved, else under a test holder released after.
        let test_holder = format!("test/{}", source.name);
        let lake = matches!(location, Location::Lake { .. });
        if lake {
            if let Err(f) = self.claim_as(&test_holder, bucket, prefix).await {
                // A refused test leaves no request behind (a bucket not
                // marked keeps the claim as one).
                let _ = self.release_as(&test_holder).await;
                return Err(f);
            }
        }
        let opened = self.reader(&location, &merged);
        let probed = match opened {
            Ok(Opened::At { files, .. }) => files
                .list_objects(prefix, None)
                .await
                .map_err(|e| classify(&e)),
            Ok(Opened::Landing) => Ok(Default::default()),
            Err(e) => Err(e),
        };
        if lake {
            let _ = self.release_as(&test_holder).await;
        }
        let page = probed?;
        Ok(Probe {
            objects: page.objects.len(),
            folders: page.folders.len(),
            more: page.next.is_some(),
        })
    }

    async fn claim(&self, source: &str, bucket: &str, prefix: &str) -> Result<(), LocationFailure> {
        self.claim_as(&holder(source), bucket, prefix).await
    }

    async fn release(&self, source: &str) -> Result<(), String> {
        self.release_as(&holder(source)).await
    }

    async fn data_buckets(&self) -> Result<Vec<String>, LocationFailure> {
        let v = self
            .core
            .get("/v1/lake/data-buckets")
            .await
            .map_err(|e| classify(&e.to_string()))?;
        let buckets = v["buckets"]
            .as_array()
            .map(|b| {
                b.iter()
                    .filter_map(|x| x.as_str().or_else(|| x["bucket"].as_str()))
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        Ok(buckets)
    }

    async fn events_target(&self, path: &str, token: &str) -> Result<String, String> {
        let body = json!({ "path": path, "token": token });
        let (_, v) = self
            .core
            .call(Method::PUT, "/v1/lake/file-events", Some(&body))
            .await
            .map_err(|e| e.to_string())?;
        Ok(v["status"].as_str().unwrap_or_default().to_string())
    }

    async fn events_bucket(&self, bucket: &str, prefixes: &[String]) -> Result<(), String> {
        let body = json!({ "prefixes": prefixes });
        self.core
            .call(
                Method::PUT,
                &format!("/v1/lake/file-events/buckets/{bucket}"),
                Some(&body),
            )
            .await
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

impl CoreLocations {
    async fn claim_as(
        &self,
        holder: &str,
        bucket: &str,
        prefix: &str,
    ) -> Result<(), LocationFailure> {
        let body = json!({ "bucket": bucket, "prefix": prefix });
        self.core
            .call(
                Method::PUT,
                &format!("/v1/lake/data-claims/{holder}"),
                Some(&body),
            )
            .await
            .map(|_| ())
            .map_err(|e| {
                tracing::warn!(holder, bucket, "a data bucket not claimed: {e}");
                classify(&e.to_string())
            })
    }

    async fn release_as(&self, holder: &str) -> Result<(), String> {
        match self
            .core
            .call(
                Method::DELETE,
                &format!("/v1/lake/data-claims/{holder}"),
                None,
            )
            .await
        {
            Ok(_) => Ok(()),
            Err(crate::core::CoreError::Answered(404, _)) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }
}

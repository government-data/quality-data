//! The lake's objects for a file source (decision 0114): signed S3 calls
//! with short-lived keys the core gives the module for its own landing
//! (`POST /v1/lake/credentials`, `write_under` [`quality::files::LANDING`]),
//! asked again five minutes before they end. Through the lake's address
//! the core names, with the machine's certificate (the lake's gate).
//! Files are streamed from and to disk, never held in memory whole.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use quality::files_api::LakeFiles;
use reqwest::{Method, StatusCode};
use serde::Deserialize;
use serde_json::json;
use tokio::io::AsyncWriteExt;
use tokio::sync::Mutex;

use crate::core::Core;

/// Keys to the module's landing, as the core answers them.
#[derive(Clone, Deserialize)]
pub(crate) struct Keys {
    access_key: String,
    secret_key: String,
    #[serde(default)]
    session_token: Option<String>,
    #[serde(default = "far")]
    expires_at: DateTime<Utc>,
    bucket: String,
    endpoint: String,
    #[serde(default = "default_region")]
    region: String,
}

fn default_region() -> String {
    sigv4::REGION.to_string()
}

fn far() -> DateTime<Utc> {
    DateTime::<Utc>::MAX_UTC
}

impl std::fmt::Debug for Keys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Keys")
            .field("bucket", &self.bucket)
            .field("endpoint", &self.endpoint)
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

impl Keys {
    /// Fixed keys (a lab, tests): never asked again.
    #[cfg(test)]
    pub(crate) fn fixed(endpoint: &str, bucket: &str, access: &str, secret: &str) -> Self {
        Self {
            access_key: access.into(),
            secret_key: secret.into(),
            session_token: None,
            expires_at: far(),
            bucket: bucket.into(),
            endpoint: endpoint.trim_end_matches('/').into(),
            region: default_region(),
        }
    }
}

/// Where keys come from.
enum Source {
    /// The module's landing in the warehouse.
    Core(Arc<Core>),
    /// A data bucket of the lake, read-only under a claimed prefix
    /// (`POST /v1/lake/data-credentials`).
    Data {
        core: Arc<Core>,
        bucket: String,
        prefix: String,
    },
    /// An S3-compatible store with a source's own keys, never asked again.
    External,
    #[cfg(test)]
    Fixed,
}

/// The landing's objects over S3.
pub(crate) struct LakeObjects {
    http: reqwest::Client,
    source: Source,
    keys: Mutex<Option<Keys>>,
    /// Keys that may also delete under the landing, asked only to empty a
    /// deleted files source's prefix (a core that predates them refuses).
    delete_keys: Mutex<Option<Keys>>,
}

/// How long before the keys end they are asked again.
const RENEW_BEFORE: chrono::Duration = chrono::Duration::minutes(5);

/// How long one object call may take: a 2 GiB file at a slow 10 MB/s.
const CALL_TIMEOUT: Duration = Duration::from_secs(600);

impl LakeObjects {
    /// Over the core: its machine client, keys from `/v1/lake/credentials`.
    pub(crate) fn over_core(core: Arc<Core>) -> Self {
        Self {
            http: core.http.clone(),
            source: Source::Core(core),
            keys: Mutex::new(None),
            delete_keys: Mutex::new(None),
        }
    }

    /// A data bucket of the lake under `prefix` (claimed), read-only.
    pub(crate) fn over_data(core: Arc<Core>, bucket: &str, prefix: &str) -> Self {
        Self {
            http: core.http.clone(),
            source: Source::Data {
                core,
                bucket: bucket.to_string(),
                prefix: prefix.to_string(),
            },
            keys: Mutex::new(None),
            delete_keys: Mutex::new(None),
        }
    }

    /// A bucket of an S3-compatible store at `endpoint` with a source's
    /// own keys, through `http` (the store's CA trusted, no machine
    /// certificate).
    pub(crate) fn external(
        http: reqwest::Client,
        place: (&str, &str, &str),
        keys: (&str, &str),
    ) -> Self {
        let (endpoint, region, bucket) = place;
        let keys = Keys {
            access_key: keys.0.to_string(),
            secret_key: keys.1.to_string(),
            session_token: None,
            expires_at: far(),
            bucket: bucket.to_string(),
            endpoint: endpoint.trim_end_matches('/').to_string(),
            region: region.to_string(),
        };
        Self {
            http,
            source: Source::External,
            keys: Mutex::new(Some(keys)),
            delete_keys: Mutex::new(None),
        }
    }

    /// With fixed keys (a lab, tests).
    #[cfg(test)]
    pub(crate) fn fixed(http: reqwest::Client, keys: Keys) -> Self {
        Self {
            http,
            source: Source::Fixed,
            keys: Mutex::new(Some(keys.clone())),
            delete_keys: Mutex::new(Some(keys)),
        }
    }

    /// Keys that write under the landing; with `delete`, delete there too.
    async fn keys(&self, delete: bool) -> Result<Keys, String> {
        let mut held = if delete {
            self.delete_keys.lock().await
        } else {
            self.keys.lock().await
        };
        if let Some(k) = held.as_ref() {
            if k.expires_at - Utc::now() > RENEW_BEFORE {
                return Ok(k.clone());
            }
        }
        if let Source::Data {
            core,
            bucket,
            prefix,
        } = &self.source
        {
            if delete {
                return Err("a data bucket is never written".into());
            }
            let body = json!({ "bucket": bucket, "prefix": prefix });
            let (_, v) = core
                .call(Method::POST, "/v1/lake/data-credentials", Some(&body))
                .await
                .map_err(|e| format!("the data bucket's keys: {e}"))?;
            let mut keys: Keys = serde_json::from_value(v)
                .map_err(|_| "the data bucket's keys: their shape".to_string())?;
            keys.endpoint = keys.endpoint.trim_end_matches('/').to_string();
            *held = Some(keys.clone());
            return Ok(keys);
        }
        let Source::Core(core) = &self.source else {
            return held.clone().ok_or_else(|| "the store: no keys".into());
        };
        let body = if delete {
            json!({ "write_under": quality::files::LANDING, "delete": true })
        } else {
            json!({ "write_under": quality::files::LANDING })
        };
        let (_, v) = core
            .call(Method::POST, "/v1/lake/credentials", Some(&body))
            .await
            .map_err(|e| format!("the lake's keys: {e}"))?;
        let mut keys: Keys =
            serde_json::from_value(v).map_err(|_| "the lake's keys: their shape".to_string())?;
        keys.endpoint = keys.endpoint.trim_end_matches('/').to_string();
        *held = Some(keys.clone());
        Ok(keys)
    }

    /// A signed request for `key`, its payload's hash `payload` (or
    /// `UNSIGNED-PAYLOAD`), with `extra` headers signed too.
    async fn request(
        &self,
        method: Method,
        key: &str,
        payload: &str,
        extra: &[(&str, &str)],
    ) -> Result<reqwest::RequestBuilder, String> {
        self.request_with(method, Some(key), &[], payload, extra)
            .await
    }

    /// A signed request with keys that may delete under the landing.
    async fn deleting(&self, key: &str) -> Result<reqwest::RequestBuilder, String> {
        let keys = self.keys(true).await?;
        self.signed(
            &keys,
            Method::DELETE,
            Some(key),
            &[],
            &sigv4::payload_hash(b""),
            &[],
        )
    }

    /// A signed request for `key` (none: the bucket) with `query`.
    async fn request_with(
        &self,
        method: Method,
        key: Option<&str>,
        query: &[(&str, &str)],
        payload: &str,
        extra: &[(&str, &str)],
    ) -> Result<reqwest::RequestBuilder, String> {
        let keys = self.keys(false).await?;
        self.signed(&keys, method, key, query, payload, extra)
    }

    fn signed(
        &self,
        keys: &Keys,
        method: Method,
        key: Option<&str>,
        query: &[(&str, &str)],
        payload: &str,
        extra: &[(&str, &str)],
    ) -> Result<reqwest::RequestBuilder, String> {
        let path = match key {
            Some(key) => format!(
                "/{}/{}",
                sigv4::encode(&keys.bucket, false),
                sigv4::encode(key, true)
            ),
            None => format!("/{}", sigv4::encode(&keys.bucket, false)),
        };
        let host = sigv4::host(&keys.endpoint).ok_or("the lake: its address")?;
        let mut headers: Vec<(&str, &str)> =
            vec![("host", host.as_str()), ("x-amz-content-sha256", payload)];
        if let Some(t) = &keys.session_token {
            headers.push(("x-amz-security-token", t.as_str()));
        }
        headers.extend_from_slice(extra);
        let request = sigv4::Request {
            method: method.as_str(),
            path: &path,
            query,
            headers: &headers,
        };
        let signed = sigv4::sign_request_in(
            &keys.region,
            "s3",
            &keys.access_key,
            &keys.secret_key,
            &request,
            Utc::now(),
        );
        let url = match query {
            [] => format!("{}{path}", keys.endpoint),
            q => format!("{}{path}?{}", keys.endpoint, sigv4::query_string(q)),
        };
        let mut request = self
            .http
            .request(method, url)
            .timeout(CALL_TIMEOUT)
            .header("x-amz-date", signed.date)
            .header("authorization", signed.authorization);
        for (name, value) in headers.iter().filter(|(n, _)| *n != "host") {
            request = request.header(*name, *value);
        }
        Ok(request)
    }

    async fn forget_on_403(&self, status: StatusCode) {
        if status == StatusCode::FORBIDDEN
            && matches!(self.source, Source::Core(_) | Source::Data { .. })
        {
            *self.keys.lock().await = None;
            *self.delete_keys.lock().await = None;
        }
    }
}

/// The keys and the continuation of a `ListObjectsV2` answer (names are
/// the platform's, `[A-Za-z0-9._/-]`; entities unescaped anyway).
fn listed(xml: &str) -> (Vec<String>, Option<String>) {
    let unescape = |s: &str| {
        s.replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&apos;", "'")
            .replace("&amp;", "&")
    };
    let between = |s: &str, tag: &str| -> Vec<String> {
        let (open, close) = (format!("<{tag}>"), format!("</{tag}>"));
        let mut out = Vec::new();
        let mut rest = s;
        while let Some(i) = rest.find(&open) {
            let after = &rest[i + open.len()..];
            let Some(j) = after.find(&close) else { break };
            out.push(unescape(&after[..j]));
            rest = &after[j + close.len()..];
        }
        out
    };
    let truncated = between(xml, "IsTruncated").first().map(String::as_str) == Some("true");
    let next = between(xml, "NextContinuationToken").into_iter().next();
    (between(xml, "Key"), next.filter(|_| truncated))
}

/// A `ListObjectsV2` answer with a delimiter: each object's key, size,
/// ETag (without its quotes) and time, the folders, and where the next
/// page starts.
fn listed_objects(xml: &str) -> quality::files_api::ObjectPage {
    let unescape = |s: &str| {
        s.replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&apos;", "'")
            .replace("&#34;", "\"")
            .replace("&amp;", "&")
    };
    let between = |s: &str, tag: &str| -> Vec<String> {
        let (open, close) = (format!("<{tag}>"), format!("</{tag}>"));
        let mut out = Vec::new();
        let mut rest = s;
        while let Some(i) = rest.find(&open) {
            let after = &rest[i + open.len()..];
            let Some(j) = after.find(&close) else { break };
            out.push(after[..j].to_string());
            rest = &after[j + close.len()..];
        }
        out
    };
    let first = |s: &str, tag: &str| between(s, tag).into_iter().next().unwrap_or_default();
    let objects = between(xml, "Contents")
        .iter()
        .map(|c| quality_files::location::Listed {
            key: unescape(&first(c, "Key")),
            size: first(c, "Size").trim().parse().unwrap_or(0),
            etag: unescape(&first(c, "ETag")).trim_matches('"').to_string(),
            modified: first(c, "LastModified"),
        })
        .collect();
    let folders = between(xml, "CommonPrefixes")
        .iter()
        .map(|c| unescape(&first(c, "Prefix")))
        .collect();
    let truncated = first(xml, "IsTruncated") == "true";
    let next = between(xml, "NextContinuationToken").into_iter().next();
    quality::files_api::ObjectPage {
        objects,
        folders,
        next: next.filter(|_| truncated),
    }
}

/// Why a store's listing failed, as a source's test names it.
pub(crate) fn classify(e: &str) -> quality::files_location::LocationFailure {
    quality::files_location::classify_text(e)
}

fn failed(key: &str, e: &reqwest::Error) -> String {
    let mut text = e.to_string();
    let mut cause = std::error::Error::source(e);
    while let Some(c) = cause {
        text.push_str(": ");
        text.push_str(&c.to_string());
        cause = c.source();
    }
    format!("the lake: {key}: {}", text.replace(['\n', '\r'], " "))
}

#[async_trait::async_trait]
impl LakeFiles for LakeObjects {
    async fn put_file(
        &self,
        key: &str,
        path: &Path,
        size: u64,
        sha256: &str,
    ) -> Result<bool, String> {
        let file = tokio::fs::File::open(path)
            .await
            .map_err(|e| format!("the spooled file: {e}"))?;
        let request = self
            .request(Method::PUT, key, sha256, &[("if-none-match", "*")])
            .await?
            .header(reqwest::header::CONTENT_LENGTH, size)
            .body(reqwest::Body::from(file));
        let response = request.send().await.map_err(|e| failed(key, &e))?;
        let status = response.status();
        match status {
            s if s.is_success() => Ok(true),
            StatusCode::PRECONDITION_FAILED => Ok(false),
            s => {
                self.forget_on_403(s).await;
                Err(format!("the lake: {key}: HTTP {}", s.as_u16()))
            }
        }
    }

    async fn head_bytes(&self, key: &str, len: u64) -> Result<Option<Vec<u8>>, String> {
        let range = format!("bytes=0-{}", len.saturating_sub(1));
        let response = self
            .request(
                Method::GET,
                key,
                &sigv4::payload_hash(b""),
                &[("range", &range)],
            )
            .await?
            .send()
            .await
            .map_err(|e| failed(key, &e))?;
        match response.status() {
            StatusCode::OK | StatusCode::PARTIAL_CONTENT => {
                let bytes = response.bytes().await.map_err(|e| failed(key, &e))?;
                let end = bytes.len().min(usize::try_from(len).unwrap_or(usize::MAX));
                Ok(Some(bytes[..end].to_vec()))
            }
            // An empty object has no byte 0.
            StatusCode::RANGE_NOT_SATISFIABLE => Ok(Some(Vec::new())),
            StatusCode::NOT_FOUND => Ok(None),
            s => {
                self.forget_on_403(s).await;
                Err(format!("the lake: {key}: HTTP {}", s.as_u16()))
            }
        }
    }

    async fn get_file(&self, key: &str, path: &Path) -> Result<bool, String> {
        let mut response = self
            .request(Method::GET, key, &sigv4::payload_hash(b""), &[])
            .await?
            .send()
            .await
            .map_err(|e| failed(key, &e))?;
        match response.status() {
            StatusCode::OK => {}
            StatusCode::NOT_FOUND => return Ok(false),
            s => {
                self.forget_on_403(s).await;
                return Err(format!("the lake: {key}: HTTP {}", s.as_u16()));
            }
        }
        let mut file = tokio::fs::File::create(path)
            .await
            .map_err(|e| format!("a local copy: {e}"))?;
        while let Some(chunk) = response.chunk().await.map_err(|e| failed(key, &e))? {
            file.write_all(&chunk)
                .await
                .map_err(|e| format!("a local copy: {e}"))?;
        }
        file.flush()
            .await
            .map_err(|e| format!("a local copy: {e}"))?;
        Ok(true)
    }

    async fn list_under(
        &self,
        prefix: &str,
        after: Option<&str>,
    ) -> Result<(Vec<String>, Option<String>), String> {
        let mut query = vec![("list-type", "2"), ("prefix", prefix)];
        if let Some(a) = after {
            query.push(("continuation-token", a));
        }
        let response = self
            .request_with(Method::GET, None, &query, &sigv4::payload_hash(b""), &[])
            .await?
            .send()
            .await
            .map_err(|e| failed(prefix, &e))?;
        match response.status() {
            StatusCode::OK => {
                let body = response.text().await.map_err(|e| failed(prefix, &e))?;
                Ok(listed(&body))
            }
            s => {
                self.forget_on_403(s).await;
                Err(format!("the lake: listing {prefix}: HTTP {}", s.as_u16()))
            }
        }
    }

    async fn list_objects(
        &self,
        prefix: &str,
        after: Option<&str>,
    ) -> Result<quality::files_api::ObjectPage, String> {
        let mut query = vec![("list-type", "2"), ("prefix", prefix), ("delimiter", "/")];
        if let Some(a) = after {
            query.push(("continuation-token", a));
        }
        let response = self
            .request_with(Method::GET, None, &query, &sigv4::payload_hash(b""), &[])
            .await?
            .send()
            .await
            .map_err(|e| failed(prefix, &e))?;
        match response.status() {
            StatusCode::OK => {
                let body = response.text().await.map_err(|e| failed(prefix, &e))?;
                Ok(listed_objects(&body))
            }
            s => {
                self.forget_on_403(s).await;
                let body = response.text().await.unwrap_or_default();
                let code = body
                    .split("<Code>")
                    .nth(1)
                    .and_then(|r| r.split("</Code>").next())
                    .unwrap_or_default()
                    .to_string();
                Err(format!(
                    "the store: listing {prefix}: HTTP {} {code}",
                    s.as_u16()
                ))
            }
        }
    }

    async fn delete(&self, key: &str) -> Result<(), String> {
        let response = self
            .deleting(key)
            .await?
            .send()
            .await
            .map_err(|e| failed(key, &e))?;
        match response.status() {
            s if s.is_success() || s == StatusCode::NOT_FOUND => Ok(()),
            s => {
                self.forget_on_403(s).await;
                Err(format!("the lake: removing {key}: HTTP {}", s.as_u16()))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_listing_reads_its_keys_and_where_it_goes_on() {
        let xml = "<ListBucketResult><IsTruncated>true</IsTruncated>\
            <Contents><Key>quality/landing/s/a.csv</Key></Contents>\
            <Contents><Key>quality/landing/s/b&amp;c.csv</Key></Contents>\
            <NextContinuationToken>tok</NextContinuationToken></ListBucketResult>";
        let (keys, next) = listed(xml);
        assert_eq!(
            keys,
            ["quality/landing/s/a.csv", "quality/landing/s/b&c.csv"]
        );
        assert_eq!(next.as_deref(), Some("tok"));
        let (none, end) =
            listed("<ListBucketResult><IsTruncated>false</IsTruncated></ListBucketResult>");
        assert!(none.is_empty() && end.is_none());
    }

    #[test]
    fn a_detailed_listing_reads_sizes_etags_times_and_folders() {
        let xml = "<ListBucketResult><IsTruncated>false</IsTruncated>\
            <Contents><Key>p/a.csv</Key><LastModified>2026-12-22T10:00:00.000Z</LastModified>\
            <ETag>&quot;abc&quot;</ETag><Size>12</Size></Contents>\
            <CommonPrefixes><Prefix>p/sub/</Prefix></CommonPrefixes></ListBucketResult>";
        let page = listed_objects(xml);
        assert_eq!(page.objects.len(), 1);
        let o = &page.objects[0];
        assert_eq!(
            (o.key.as_str(), o.size, o.etag.as_str()),
            ("p/a.csv", 12, "abc")
        );
        assert_eq!(o.modified, "2026-12-22T10:00:00.000Z");
        assert_eq!(page.folders, ["p/sub/"]);
        assert!(page.next.is_none());
    }

    #[test]
    fn failures_are_named_for_the_form() {
        use quality::files_location::LocationFailure as F;
        assert_eq!(classify("HTTP 403 AccessDenied"), F::LocationDenied);
        assert_eq!(
            classify("the store: listing p/: HTTP 404 NoSuchBucket"),
            F::LocationNotFound
        );
        assert_eq!(
            classify("core answered 422 not_a_data_bucket"),
            F::NotADataBucket
        );
        assert_eq!(
            classify("invalid peer certificate: UnknownIssuer"),
            F::LocationTls
        );
        assert_eq!(
            classify("error sending request: connection refused"),
            F::LocationUnreachable
        );
    }

    #[test]
    fn keys_are_never_shown() {
        let k = Keys::fixed("http://lake:9000/", "qd-lake", "AK", "very-secret");
        let shown = format!("{k:?}");
        assert!(!shown.contains("very-secret") && !shown.contains("AK"));
        assert_eq!(k.endpoint, "http://lake:9000");
    }

    #[tokio::test]
    async fn fixed_keys_are_used_as_given() {
        let k = Keys::fixed("http://lake:9000", "qd-lake", "AK", "SK");
        let objects = LakeObjects::fixed(reqwest::Client::new(), k);
        let r = objects
            .request(
                Method::GET,
                "quality/landing/a b.csv",
                "UNSIGNED-PAYLOAD",
                &[],
            )
            .await
            .unwrap()
            .build()
            .unwrap();
        assert_eq!(
            r.url().as_str(),
            "http://lake:9000/qd-lake/quality/landing/a%20b.csv"
        );
        assert!(r.headers()["authorization"]
            .to_str()
            .unwrap()
            .starts_with("AWS4-HMAC-SHA256 Credential=AK/"));
    }
}

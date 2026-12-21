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
        }
    }
}

/// Where keys come from.
enum Source {
    Core(Arc<Core>),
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
        #[cfg_attr(not(test), allow(irrefutable_let_patterns))]
        let Source::Core(core) = &self.source
        else {
            return held.clone().ok_or_else(|| "the lake: no keys".into());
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
        let signed = sigv4::sign_request(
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
        if status == StatusCode::FORBIDDEN && matches!(self.source, Source::Core(_)) {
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

fn failed(key: &str, e: &reqwest::Error) -> String {
    format!(
        "the lake: {key}: {}",
        e.to_string().replace(['\n', '\r'], " ")
    )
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

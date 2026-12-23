//! What the job runners' routes (`/internal/quality/v1/runs/…`) need,
//! now that the module is not the core (decision 0107):
//!
//! - who calls: a live machine token of the core's provider for the
//!   audience `core` ([`RunnerTokens`]), from the machine client of the
//!   module that provides `orchestration` or of one that requires it
//!   (decision 0090, ruling 109), as the core's `/v1/modules` says
//!   ([`spawn_callers`]);
//! - the bundles' signature: the module's own ES256 key
//!   ([`BundleKey`], its secret `bundle-key`; ruled by the user on
//!   2026-12-04), published at `GET /internal/quality/v1/jwks` for the
//!   runners to verify;
//! - the jobs' Trino tokens, from the core ([`CoreTrino`]);
//! - the record of what a job was given, in the core's audit chain
//!   ([`CoreIssues`]).

use std::sync::Arc;
use std::time::Duration;

use axum::routing::get;
use axum::{Json, Router};
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine as _;
use quality::bundle::BundleSigner;
use quality::job_sources::IssueLog;
use quality::machine_tokens::{MachineCaller, MachineTokens};
use quality::orchestrator_callers::{is_requirers_client, Provider};
use quality::results_callers::{is_readers_client, Readers};
use quality::run_token_api::{TrinoToken, TrinoTokens, TrinoUser};
use reqwest::Method;
use ring::rand::SystemRandom;
use ring::signature::{
    EcdsaKeyPair, KeyPair, UnparsedPublicKey, ECDSA_P256_SHA256_FIXED,
    ECDSA_P256_SHA256_FIXED_SIGNING,
};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::core::keys::machine_caller;
use crate::core::{Core, CORE_AUDIENCE};

/// Machine tokens of the core's provider for the audience `core`.
pub(crate) struct RunnerTokens(pub(crate) Arc<Core>);

impl MachineTokens for RunnerTokens {
    fn client(&self, token: &str) -> Option<MachineCaller> {
        let claims = self.0.keys.verified(token)?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_secs();
        let (client, machine) = machine_caller(&claims, &self.0.issuer, CORE_AUDIENCE, now)?;
        Some(MachineCaller { client, machine })
    }
}

/// Keeps `provider` up to date with the core's `/v1/modules`, every
/// minute: the module that provides orchestration, and the machine clients
/// of the modules that require it; `readers`, those of the modules that
/// require `quality-results`.
pub(crate) fn spawn_callers(core: Arc<Core>, provider: Provider, readers: Readers) {
    tokio::spawn(async move {
        loop {
            match core.get("/v1/modules").await {
                Ok(v) => {
                    let modules = v["modules"].clone();
                    provider.update(&modules);
                    provider.update_requirers(requirers(&modules, is_requirers_client));
                    readers.update(requirers(&modules, is_readers_client));
                }
                Err(e) => tracing::warn!("the installed modules: {e}"),
            }
            tokio::time::sleep(Duration::from_secs(60)).await;
        }
    });
}

/// The machine clients whose modules' `requires` pass `gate`.
fn requirers(modules: &Value, gate: fn(bool, &[String]) -> bool) -> Vec<String> {
    modules
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|m| m["machine_clients"].as_array().cloned().unwrap_or_default())
        .filter(|c| {
            let requires: Vec<String> =
                serde_json::from_value(c["requires"].clone()).unwrap_or_default();
            gate(true, &requires)
        })
        .filter_map(|c| c["id"].as_str().map(str::to_string))
        .collect()
}

/// The module's ES256 key for the bundles.
pub(crate) struct BundleKey {
    pair: EcdsaKeyPair,
    kid: String,
}

impl std::fmt::Debug for BundleKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BundleKey").field("kid", &self.kid).finish()
    }
}

impl BundleKey {
    /// From `QUALITY_BUNDLE_KEY` or its `_FILE`: PKCS#8 in standard base64,
    /// as the update agent makes a `p256` secret. `None` without it.
    pub(crate) fn from_env() -> Result<Option<Self>, String> {
        let Some(raw) = quality_store::key_from_env("QUALITY_BUNDLE_KEY")? else {
            return Ok(None);
        };
        let pkcs8 = STANDARD
            .decode(raw.trim())
            .map_err(|_| "QUALITY_BUNDLE_KEY: not base64".to_string())?;
        Self::from_pkcs8(&pkcs8).map(Some)
    }

    pub(crate) fn from_pkcs8(pkcs8: &[u8]) -> Result<Self, String> {
        let pair = EcdsaKeyPair::from_pkcs8(
            &ECDSA_P256_SHA256_FIXED_SIGNING,
            pkcs8,
            &SystemRandom::new(),
        )
        .map_err(|_| "QUALITY_BUNDLE_KEY: not a P-256 key in PKCS#8".to_string())?;
        let digest = ring::digest::digest(&ring::digest::SHA256, pair.public_key().as_ref());
        let kid = URL_SAFE_NO_PAD.encode(&digest.as_ref()[..12]);
        Ok(Self { pair, kid })
    }

    /// The key as a JWKS document.
    pub(crate) fn jwks(&self) -> Value {
        let point = self.pair.public_key().as_ref();
        json!({ "keys": [{
            "kty": "EC", "crv": "P-256", "use": "sig", "alg": "ES256", "kid": self.kid,
            "x": URL_SAFE_NO_PAD.encode(&point[1..33]),
            "y": URL_SAFE_NO_PAD.encode(&point[33..65]),
        }] })
    }

    /// `GET /internal/quality/v1/jwks`: the key the runners verify the
    /// bundles with. Public: it holds no secret.
    pub(crate) fn routes(self: &Arc<Self>) -> Router {
        let jwks = self.jwks();
        Router::new().route(
            "/internal/quality/v1/jwks",
            get(move || {
                let jwks = jwks.clone();
                async move { Json(jwks) }
            }),
        )
    }
}

impl BundleSigner for BundleKey {
    fn sign(&self, typ: &str, claims: &str) -> String {
        let head = json!({ "alg": "ES256", "typ": typ, "kid": self.kid }).to_string();
        let signed = format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(head),
            URL_SAFE_NO_PAD.encode(claims)
        );
        let signature = self
            .pair
            .sign(&SystemRandom::new(), signed.as_bytes())
            .map(|s| URL_SAFE_NO_PAD.encode(s.as_ref()))
            .unwrap_or_default();
        format!("{signed}.{signature}")
    }

    fn verify(&self, typ: &str, token: &str) -> Option<String> {
        let mut parts = token.split('.');
        let (head, claims, signature) = (parts.next()?, parts.next()?, parts.next()?);
        if parts.next().is_some() {
            return None;
        }
        let h: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(head).ok()?).ok()?;
        if h["alg"] != "ES256" || h["typ"] != typ || h["kid"] != self.kid.as_str() {
            return None;
        }
        let signature = URL_SAFE_NO_PAD.decode(signature).ok()?;
        UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, self.pair.public_key().as_ref())
            .verify(format!("{head}.{claims}").as_bytes(), &signature)
            .ok()?;
        String::from_utf8(URL_SAFE_NO_PAD.decode(claims).ok()?).ok()
    }
}

/// The jobs' Trino tokens, from the core's `/v1/tokens/trino`.
pub(crate) struct CoreTrino(pub(crate) Arc<Core>);

#[async_trait::async_trait]
impl TrinoTokens for CoreTrino {
    async fn issue(
        &self,
        job: Uuid,
        user: TrinoUser,
        dataset: &str,
        actor: &str,
    ) -> Result<TrinoToken, String> {
        let body = json!({ "job": job.to_string(), "user": user.as_str(),
                           "dataset": dataset, "actor": actor });
        let (_, v) = self
            .0
            .call(Method::POST, "/v1/tokens/trino", Some(&body))
            .await
            .map_err(|e| e.to_string())?;
        match (v["access_token"].as_str(), v["expires_in"].as_u64()) {
            (Some(token), Some(expires_in)) => Ok(TrinoToken {
                access_token: token.to_string(),
                expires_in,
            }),
            _ => Err("the core's Trino token: its shape".into()),
        }
    }
}

/// What a job was given, in the core's audit chain: the machine as the
/// service account, the job, and the job's kind under the module's prefix.
pub(crate) struct CoreIssues(pub(crate) Arc<Core>);

#[async_trait::async_trait]
impl IssueLog for CoreIssues {
    async fn issued(
        &self,
        job: Uuid,
        kind: &str,
        machine: &str,
        ip: &str,
        resource: &str,
    ) -> Result<(), String> {
        let body = json!({
            "event": "credentials_issued", "service_account": machine,
            "job": job.to_string(), "action": format!("quality:job:{kind}"),
            "resource": resource, "ip": ip,
        });
        self.0
            .call(Method::POST, "/v1/audit", Some(&body))
            .await
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> BundleKey {
        let pkcs8 =
            EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &SystemRandom::new())
                .unwrap();
        BundleKey::from_pkcs8(pkcs8.as_ref()).unwrap()
    }

    #[test]
    fn a_bundle_verifies_with_its_key_and_typ_only() {
        let k = key();
        let jws = k.sign("qd-bundle+jwt", r#"{"job":"j"}"#);
        assert_eq!(
            k.verify("qd-bundle+jwt", &jws).as_deref(),
            Some(r#"{"job":"j"}"#)
        );
        assert!(k.verify("at+jwt", &jws).is_none(), "another typ");
        assert!(key().verify("qd-bundle+jwt", &jws).is_none(), "another key");
        let jwks = k.jwks();
        assert_eq!(jwks["keys"][0]["crv"], "P-256");
        assert_eq!(jwks["keys"][0]["kid"], k.kid.as_str());
    }

    #[test]
    fn a_runners_token_of_the_cores_provider_names_its_client_and_machine() {
        use crate::core::keys::{CoreKeys, Key};
        use crate::core::token::MachineClient;
        use ring::signature::Ed25519KeyPair;

        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
        let pair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
        let client = MachineClient {
            id: "quality-machine".into(),
            secret: "s".into(),
        };
        let mut core = Core::new(
            reqwest::Client::new(),
            "https://qd.test/api",
            "https://qd.test/api",
            client,
        );
        core.keys = CoreKeys::fixed(vec![(
            "k1".into(),
            Key::Ed25519(pair.public_key().as_ref().to_vec()),
        )]);
        let tokens = RunnerTokens(Arc::new(core));
        let claims = json!({ "iss": "https://qd.test/api", "aud": "core", "exp": u64::MAX / 2,
                             "client_id": "engine-trino-runner", "machine": "worker-1" });
        let enc = |v: &Value| URL_SAFE_NO_PAD.encode(v.to_string());
        let head = json!({ "alg": "EdDSA", "typ": "at+jwt", "kid": "k1" });
        let signed = format!("{}.{}", enc(&head), enc(&claims));
        let token = format!(
            "{signed}.{}",
            URL_SAFE_NO_PAD.encode(pair.sign(signed.as_bytes()).as_ref())
        );
        assert_eq!(
            tokens.client(&token),
            Some(MachineCaller {
                client: "engine-trino-runner".into(),
                machine: Some("worker-1".into())
            })
        );
        assert!(tokens.client("not.a.token").is_none());
    }

    #[test]
    fn the_requirers_are_the_clients_of_modules_that_require_orchestration() {
        let modules = json!([
            { "name": "engine-trino", "machine_clients": [
                { "id": "engine-trino-machine", "requires": ["orchestration", "sql-query"] },
                { "id": "engine-trino-runner", "requires": ["orchestration"] }] },
            { "name": "bi-superset", "machine_clients": [
                { "id": "bi-superset-machine", "requires": ["sql-query", "quality-results"] }] },
        ]);
        assert_eq!(
            requirers(&modules, is_requirers_client),
            ["engine-trino-machine", "engine-trino-runner"]
        );
        assert_eq!(
            requirers(&modules, is_readers_client),
            ["bi-superset-machine"]
        );
    }
}

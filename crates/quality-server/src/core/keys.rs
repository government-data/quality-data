//! The core's provider keys (`<issuer>/oauth/jwks`), which sign the
//! machine tokens of whoever calls the module's internal routes (the job
//! runners, the orchestrator): Ed25519 (`EdDSA`) and P-256 (`ES256`).
//! Read again every five minutes in the background ([`CoreKeys::spawn`]);
//! a check reads the last ones held, so it never waits on the network.
//! Kept when a read fails.

use std::sync::{Arc, RwLock};
use std::time::Duration;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use ring::signature::{UnparsedPublicKey, ECDSA_P256_SHA256_FIXED, ED25519};
use serde_json::Value;

/// How often the keys are read again.
const EVERY: Duration = Duration::from_secs(300);

/// A public key of the provider: its algorithm and bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Key {
    Ed25519(Vec<u8>),
    /// An uncompressed point, `04 ‖ x ‖ y`.
    P256(Vec<u8>),
}

#[derive(Debug, Clone)]
pub(crate) struct CoreKeys {
    http: reqwest::Client,
    url: String,
    held: Arc<RwLock<Vec<(String, Key)>>>,
}

impl CoreKeys {
    pub(crate) fn new(http: reqwest::Client, issuer: &str) -> Self {
        Self {
            http,
            url: format!("{issuer}/oauth/jwks"),
            held: Arc::default(),
        }
    }

    /// Keys held from the start, for tests.
    #[cfg(test)]
    pub(crate) fn fixed(held: Vec<(String, Key)>) -> Self {
        let keys = Self::new(reqwest::Client::new(), "https://unused");
        *keys.held.write().unwrap() = held;
        keys
    }

    /// Reads them now and every [`EVERY`].
    pub(crate) fn spawn(&self) {
        let keys = self.clone();
        tokio::spawn(async move {
            loop {
                match keys.fetch().await {
                    Some(read) => {
                        if let Ok(mut held) = keys.held.write() {
                            *held = read;
                        }
                    }
                    None => tracing::warn!("the core's keys were not read; the last ones stay"),
                }
                tokio::time::sleep(EVERY).await;
            }
        });
    }

    async fn fetch(&self) -> Option<Vec<(String, Key)>> {
        let jwks: Value = self
            .http
            .get(&self.url)
            .send()
            .await
            .ok()?
            .json()
            .await
            .ok()?;
        Some(from_jwks(&jwks))
    }

    /// The claims of `token`, an access token (`at+jwt`) signed by one of
    /// the keys held.
    pub(crate) fn verified(&self, token: &str) -> Option<Value> {
        let keys = self.held.read().ok()?;
        verified_claims(token, &keys)
    }
}

/// The Ed25519 and P-256 keys of a JWKS document, by key id.
pub(crate) fn from_jwks(jwks: &Value) -> Vec<(String, Key)> {
    let Some(keys) = jwks.get("keys").and_then(Value::as_array) else {
        return Vec::new();
    };
    keys.iter()
        .filter_map(|k| {
            let kid = k.get("kid")?.as_str()?.to_string();
            let part = |name: &str| URL_SAFE_NO_PAD.decode(k.get(name)?.as_str()?).ok();
            let key = match (k.get("kty")?.as_str()?, k.get("crv")?.as_str()?) {
                ("OKP", "Ed25519") => Key::Ed25519(part("x")?),
                ("EC", "P-256") => {
                    let mut point = vec![4u8];
                    point.extend(part("x")?);
                    point.extend(part("y")?);
                    Key::P256(point)
                }
                _ => return None,
            };
            Some((kid, key))
        })
        .collect()
}

/// The claims of `token`, a compact JWS of `typ` `at+jwt` signed by one of
/// `keys`; its issuer, audience and expiry are the caller's to check.
pub(crate) fn verified_claims(token: &str, keys: &[(String, Key)]) -> Option<Value> {
    let mut parts = token.split('.');
    let (header, claims, signature) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    let head: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(header).ok()?).ok()?;
    if head.get("typ")?.as_str()? != "at+jwt" {
        return None;
    }
    let kid = head.get("kid")?.as_str()?;
    let (_, key) = keys.iter().find(|(k, _)| k == kid)?;
    let signature = URL_SAFE_NO_PAD.decode(signature).ok()?;
    let signed = format!("{header}.{claims}");
    let ok = match (head.get("alg")?.as_str()?, key) {
        ("EdDSA", Key::Ed25519(k)) => UnparsedPublicKey::new(&ED25519, k)
            .verify(signed.as_bytes(), &signature)
            .is_ok(),
        ("ES256", Key::P256(k)) => UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, k)
            .verify(signed.as_bytes(), &signature)
            .is_ok(),
        _ => false,
    };
    if !ok {
        return None;
    }
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(claims).ok()?).ok()
}

/// A machine token's client and the machine it names, if `claims` are of
/// `issuer`, for `audience`, live at `now` (seconds since the epoch).
pub(crate) fn machine_caller(
    claims: &Value,
    issuer: &str,
    audience: &str,
    now: u64,
) -> Option<(String, Option<String>)> {
    let audience_ok = match claims.get("aud")? {
        Value::String(a) => a == audience,
        Value::Array(all) => all.iter().any(|a| a.as_str() == Some(audience)),
        _ => false,
    };
    let live =
        claims.get("iss")?.as_str()? == issuer && claims.get("exp")?.as_u64()? > now && audience_ok;
    if !live {
        return None;
    }
    let client = claims.get("client_id")?.as_str()?.to_string();
    let machine = match claims.get("machine") {
        None => None,
        Some(m) => Some(m.as_str()?.to_string()),
    };
    Some((client, machine))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::rand::SystemRandom;
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use serde_json::json;

    fn token(pair: &Ed25519KeyPair, kid: &str, claims: &Value) -> String {
        let head = json!({ "alg": "EdDSA", "typ": "at+jwt", "kid": kid });
        let enc = |v: &Value| URL_SAFE_NO_PAD.encode(v.to_string());
        let signed = format!("{}.{}", enc(&head), enc(claims));
        let sig = URL_SAFE_NO_PAD.encode(pair.sign(signed.as_bytes()).as_ref());
        format!("{signed}.{sig}")
    }

    #[test]
    fn a_machine_token_of_the_core_names_its_client_and_machine() {
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
        let pair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
        let jwks = json!({ "keys": [{ "kty": "OKP", "crv": "Ed25519", "kid": "k1",
            "x": URL_SAFE_NO_PAD.encode(pair.public_key().as_ref()) }] });
        let keys = from_jwks(&jwks);
        let claims = json!({ "iss": "https://qd.test/api", "aud": "core", "exp": 2_000,
                             "client_id": "engine-trino-runner", "machine": "worker-1" });
        let t = token(&pair, "k1", &claims);
        let read = verified_claims(&t, &keys).unwrap();
        assert_eq!(
            machine_caller(&read, "https://qd.test/api", "core", 1_000),
            Some(("engine-trino-runner".into(), Some("worker-1".into())))
        );
        assert_eq!(
            machine_caller(&read, "https://qd.test/api", "core", 3_000),
            None,
            "expired"
        );
        assert_eq!(
            machine_caller(&read, "https://qd.test/api", "trino", 1_000),
            None
        );
        assert_eq!(
            machine_caller(&read, "https://other/api", "core", 1_000),
            None
        );
        assert!(
            verified_claims(&token(&pair, "k2", &claims), &keys).is_none(),
            "unknown key"
        );
        let mut forged = t.clone();
        forged.push('x');
        assert!(verified_claims(&forged, &keys).is_none());
    }
}

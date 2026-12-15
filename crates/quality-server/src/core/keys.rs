//! The core's provider keys (`<issuer>/oauth/jwks`), which sign the
//! machine tokens of whoever calls the module's internal routes (the job
//! runners, the orchestrator): Ed25519 (`EdDSA`) and P-256 (`ES256`).
//! Read again every five minutes in the background ([`CoreKeys::spawn`]);
//! a check reads the last ones held, so it never waits on the network.
//! Kept when a read fails. While none are held (the module started before
//! the core answered) they are read again within seconds, one second
//! after a failed read, then twice as long each time up to half a minute;
//! a token signed by a key not held asks for them again at once, at most
//! every ten seconds (a key the core rotated in).

use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use tokio::sync::Notify;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use ring::signature::{UnparsedPublicKey, ECDSA_P256_SHA256_FIXED, ED25519};
use serde_json::Value;

/// How often the keys are read again.
const EVERY: Duration = Duration::from_secs(300);

/// The wait after the first failed read while none are held (then twice
/// as long each time, up to [`MOST_WAIT`]).
const FIRST_WAIT: Duration = Duration::from_secs(1);

/// The longest wait between reads while none are held.
const MOST_WAIT: Duration = Duration::from_secs(30);

/// The shortest gap between two reads asked for by an unknown key.
const ASK_GAP: Duration = Duration::from_secs(10);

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
    /// Wakes the background reads early: a token's key is not held.
    ask: Arc<Notify>,
    /// When a read was last asked for so.
    asked: Arc<Mutex<Option<Instant>>>,
    /// The waits: between reads while none are held (first, longest), and
    /// between two reads asked for by an unknown key.
    waits: (Duration, Duration, Duration),
}

impl CoreKeys {
    pub(crate) fn new(http: reqwest::Client, issuer: &str) -> Self {
        Self {
            http,
            url: format!("{issuer}/oauth/jwks"),
            held: Arc::default(),
            ask: Arc::default(),
            asked: Arc::default(),
            waits: (FIRST_WAIT, MOST_WAIT, ASK_GAP),
        }
    }

    /// Keys held from the start, for tests.
    #[cfg(test)]
    pub(crate) fn fixed(held: Vec<(String, Key)>) -> Self {
        let keys = Self::new(reqwest::Client::new(), "https://unused");
        *keys.held.write().unwrap() = held;
        keys
    }

    /// Reads them now and every [`EVERY`]; while none are held, again
    /// within seconds; sooner when a token's key is not held.
    pub(crate) fn spawn(&self) {
        let keys = self.clone();
        tokio::spawn(async move {
            let (first, most, _) = keys.waits;
            let mut failing = first;
            loop {
                let read = keys.fetch().await.filter(|r| !r.is_empty());
                let held = keys.held.read().map(|h| !h.is_empty()).unwrap_or(false);
                let wait = match read {
                    Some(read) => {
                        if !held {
                            tracing::info!(keys = read.len(), "the core's keys were read");
                        }
                        if let Ok(mut h) = keys.held.write() {
                            *h = read;
                        }
                        failing = first;
                        EVERY
                    }
                    None if held => {
                        tracing::warn!("the core's keys were not read; the last ones stay");
                        EVERY
                    }
                    None => {
                        let wait = failing;
                        tracing::warn!(
                            again_in_ms = u64::try_from(wait.as_millis()).unwrap_or(u64::MAX),
                            "the core's keys were not read and none are held: machine calls are refused until they are"
                        );
                        failing = (failing * 2).min(most);
                        wait
                    }
                };
                tokio::select! {
                    () = tokio::time::sleep(wait) => {}
                    () = keys.ask.notified() => {}
                }
            }
        });
    }

    /// Asks the background reads for the keys again now, at most once per
    /// [`ASK_GAP`].
    fn ask_again(&self) {
        let gap = self.waits.2;
        let mut asked = self.asked.lock().unwrap_or_else(|e| e.into_inner());
        if asked.is_some_and(|at| at.elapsed() < gap) {
            return;
        }
        *asked = Some(Instant::now());
        self.ask.notify_one();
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
        let known = key_id(token).is_some_and(|kid| keys.iter().any(|(k, _)| *k == kid));
        let claims = verified_claims(token, &keys);
        drop(keys);
        // None held, or a key the core may have rotated in: read them again.
        if claims.is_none() && !known {
            self.ask_again();
        }
        claims
    }
}

/// The key id in a compact JWS's header.
fn key_id(token: &str) -> Option<String> {
    let header = token.split('.').next()?;
    let head: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(header).ok()?).ok()?;
    Some(head.get("kid")?.as_str()?.to_string())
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

    fn jwks(pairs: &[(&Ed25519KeyPair, &str)]) -> Value {
        let keys: Vec<Value> = pairs
            .iter()
            .map(|(p, kid)| {
                json!({ "kty": "OKP", "crv": "Ed25519", "kid": kid,
                        "x": URL_SAFE_NO_PAD.encode(p.public_key().as_ref()) })
            })
            .collect();
        json!({ "keys": keys })
    }

    fn pair() -> Ed25519KeyPair {
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
        Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap()
    }

    /// Until `f` holds, at most `within`.
    async fn soon(within: Duration, f: impl Fn() -> bool) -> bool {
        let start = Instant::now();
        while start.elapsed() < within {
            if f() {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        f()
    }

    #[tokio::test]
    async fn keys_not_held_are_read_again_soon_and_an_unknown_key_asks_for_them() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let served: Arc<Mutex<Option<Value>>> = Arc::default();
        let calls = Arc::new(AtomicUsize::new(0));
        let app = {
            let (served, calls) = (Arc::clone(&served), Arc::clone(&calls));
            axum::Router::new().route(
                "/oauth/jwks",
                axum::routing::get(move || {
                    let (served, calls) = (Arc::clone(&served), Arc::clone(&calls));
                    async move {
                        calls.fetch_add(1, Ordering::SeqCst);
                        match served.lock().unwrap().clone() {
                            Some(v) => Ok(axum::Json(v)),
                            None => Err(axum::http::StatusCode::SERVICE_UNAVAILABLE),
                        }
                    }
                }),
            )
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let ms = Duration::from_millis;
        let mut keys = CoreKeys::new(reqwest::Client::new(), &format!("http://{addr}"));
        keys.waits = (ms(20), ms(80), ms(200));
        keys.spawn();
        let (one, two) = (pair(), pair());
        let claims = json!({ "iss": "https://qd.test/api", "aud": "core", "exp": 2_000,
                             "client_id": "engine-trino-runner" });
        let t1 = token(&one, "k1", &claims);
        // The core not answering yet: asked again and again, quickly.
        assert!(soon(ms(2_000), || calls.load(Ordering::SeqCst) >= 3).await);
        assert!(keys.verified(&t1).is_none());
        // The core answers: the keys come within the longest wait.
        *served.lock().unwrap() = Some(jwks(&[(&one, "k1")]));
        assert!(soon(ms(2_000), || keys.verified(&t1).is_some()).await);
        // Held now: the next read is five minutes away.
        let after = calls.load(Ordering::SeqCst);
        tokio::time::sleep(ms(300)).await;
        assert_eq!(calls.load(Ordering::SeqCst), after, "no read while held");
        // A forged token of a known key asks for nothing.
        let mut forged = t1.clone();
        forged.push('x');
        assert!(keys.verified(&forged).is_none());
        tokio::time::sleep(ms(100)).await;
        assert_eq!(calls.load(Ordering::SeqCst), after);
        // A key rotated in: the first token of it asks for the keys again.
        *served.lock().unwrap() = Some(jwks(&[(&one, "k1"), (&two, "k2")]));
        let t2 = token(&two, "k2", &claims);
        assert!(keys.verified(&t2).is_none());
        assert!(soon(ms(2_000), || keys.verified(&t2).is_some()).await);
        assert_eq!(calls.load(Ordering::SeqCst), after + 1);
        // Asked for at most once per gap.
        let t3 = token(&pair(), "k3", &claims);
        for _ in 0..20 {
            assert!(keys.verified(&t3).is_none());
        }
        tokio::time::sleep(ms(100)).await;
        assert!(calls.load(Ordering::SeqCst) <= after + 2);
    }
}

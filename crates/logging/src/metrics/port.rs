//! A service's metrics on a port of their own (decisions 0093 point 3 and
//! 0102), for the observability module's Alloy, which scrapes every
//! container labelled `qd.metrics.port`: `GET /metrics` answers a
//! [`Metrics`]' text, every other path 404. Behind the feature `port`,
//! so a service that serves none builds no HTTP server.
//!
//! - `QD_METRICS_ADDR` (`0.0.0.0:9464`): where it listens. Unset or empty,
//!   no listener.
//! - `QD_METRICS_TLS_DIR` (the service's default: the node agent's
//!   directory, `/run/qd-node`): `ca.crt` and `machine.pem` (the
//!   certificate then the key), read again whenever either changes. The
//!   listener presents the machine's certificate and asks every client for
//!   one of the CA (mutual TLS, as every hop of decision 0071, point 6); no
//!   role is checked. `off` serves plain HTTP, for development only.
//!   A client certificate the installation revoked is refused after the
//!   handshake ([`super::revoked`]: the node agent's `revoked-serials` and
//!   `revoked-before` in the same directory, read at every connection;
//!   without them, the CA's check alone).

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use axum::response::IntoResponse;
use axum::routing::get;
use axum::serve::Listener;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::ServerConfig;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_rustls::server::TlsStream;
use tokio_rustls::TlsAcceptor;

use super::Metrics;

/// The listener of `QD_METRICS_ADDR`, if set, serving `metrics`' text, its
/// certificates from `QD_METRICS_TLS_DIR` or else `tls_dir`. Says where it
/// listens; `None` when `QD_METRICS_ADDR` is unset.
pub async fn spawn(metrics: Arc<Metrics>, tls_dir: &Path) -> Result<Option<SocketAddr>, String> {
    let Some(addr) = env_value("QD_METRICS_ADDR") else {
        return Ok(None);
    };
    let tcp = TcpListener::bind(&addr)
        .await
        .map_err(|e| format!("QD_METRICS_ADDR {addr}: {e}"))?;
    let tls = match env_value("QD_METRICS_TLS_DIR") {
        Some(dir) if dir.eq_ignore_ascii_case("off") => None,
        Some(dir) => Some(PathBuf::from(dir)),
        None => Some(tls_dir.to_path_buf()),
    };
    serve(tcp, tls, metrics)
        .map(Some)
        .map_err(|e| format!("QD_METRICS_ADDR {addr}: {e}"))
}

/// As [`spawn`] on a task of its own: a failure to listen is logged and the
/// service goes on without its port.
pub fn spawn_logged(metrics: Arc<Metrics>, tls_dir: PathBuf) {
    tokio::spawn(async move {
        if let Err(e) = spawn(metrics, &tls_dir).await {
            tracing::error!("metrics port: {e}");
        }
    });
}

/// A variable's value, trimmed; `None` when unset or empty.
fn env_value(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// How long a client has to finish the handshake.
const HANDSHAKE: Duration = Duration::from_secs(10);

/// The text format's content type.
const TEXT: &str = "text/plain; version=0.0.4; charset=utf-8";

/// Serves `metrics` on `tcp` from now on: with mutual TLS from the node
/// agent's directory `tls`, or plain HTTP without one.
pub fn serve(
    tcp: TcpListener,
    tls: Option<PathBuf>,
    metrics: Arc<Metrics>,
) -> std::io::Result<SocketAddr> {
    let local = tcp.local_addr()?;
    let router = router(metrics);
    let Some(dir) = tls else {
        tracing::info!(addr = %local, "metrics over plain HTTP");
        tokio::spawn(async move {
            if let Err(e) = axum::serve(tcp, router).await {
                tracing::error!("metrics port: {e}");
            }
        });
        return Ok(local);
    };
    let certs = Arc::new(Certs::new(dir));
    // The node agent may not have written them yet: each handshake reads
    // them again.
    if let Err(e) = certs.config() {
        tracing::warn!(error = %e, "metrics port: the machine's certificate");
    }
    tracing::info!(addr = %local, "metrics over mutual TLS");
    let listener = MtlsListener::new(tcp, certs)?;
    tokio::spawn(async move {
        if let Err(e) = axum::serve(listener, router).await {
            tracing::error!("metrics port: {e}");
        }
    });
    Ok(local)
}

/// `GET /metrics` alone.
fn router(metrics: Arc<Metrics>) -> axum::Router {
    axum::Router::new().route(
        "/metrics",
        get(move || {
            let metrics = metrics.clone();
            async move { ([(axum::http::header::CONTENT_TYPE, TEXT)], metrics.render()).into_response() }
        }),
    )
}

/// The machine's certificate and the CA, from the node agent's directory.
#[derive(Debug)]
struct Certs {
    dir: PathBuf,
    current: Mutex<Option<(Stamp, Arc<ServerConfig>)>>,
}

type Stamp = (SystemTime, SystemTime);

impl Certs {
    fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            current: Mutex::new(None),
        }
    }

    /// The server's configuration, built again when a file changed.
    fn config(&self) -> Result<Arc<ServerConfig>, String> {
        let (ca, pem) = (self.dir.join("ca.crt"), self.dir.join("machine.pem"));
        let stamp = (modified(&ca)?, modified(&pem)?);
        let mut current = self.current.lock().map_err(|_| "a poisoned lock")?;
        if let Some((held, config)) = current.as_ref() {
            if *held == stamp {
                return Ok(config.clone());
            }
        }
        let config = Arc::new(build(&read(&ca)?, &read(&pem)?)?);
        *current = Some((stamp, config.clone()));
        Ok(config)
    }
}

fn modified(path: &Path) -> Result<SystemTime, String> {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .map_err(|e| format!("{}: {e}", path.display()))
}

fn read(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

/// A server presenting `bundle` that asks for a client certificate of `ca`.
fn build(ca: &str, bundle: &str) -> Result<ServerConfig, String> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut roots = rustls::RootCertStore::empty();
    for cert in CertificateDer::pem_slice_iter(ca.as_bytes()) {
        let cert = cert.map_err(|e| format!("the CA's certificate: {e}"))?;
        roots
            .add(cert)
            .map_err(|e| format!("the CA as a root: {e}"))?;
    }
    let verifier =
        rustls::server::WebPkiClientVerifier::builder_with_provider(roots.into(), provider.clone())
            .build()
            .map_err(|e| format!("a client verifier: {e}"))?;
    let chain = CertificateDer::pem_slice_iter(bundle.as_bytes())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("the machine's certificate: {e}"))?;
    let key = PrivateKeyDer::from_pem_slice(bundle.as_bytes())
        .map_err(|e| format!("the machine's key: {e}"))?;
    ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("TLS versions: {e}"))?
        .with_client_cert_verifier(verifier)
        .with_single_cert(chain, key)
        .map_err(|e| format!("the machine's certificate: {e}"))
}

/// Connections that finished a mutual TLS handshake, each handshake on its
/// own task so a slow client holds no other.
struct MtlsListener {
    accepted: mpsc::Receiver<(TlsStream<TcpStream>, SocketAddr)>,
    local: SocketAddr,
}

impl MtlsListener {
    fn new(tcp: TcpListener, certs: Arc<Certs>) -> std::io::Result<Self> {
        let local = tcp.local_addr()?;
        let (tx, accepted) = mpsc::channel(16);
        tokio::spawn(async move {
            loop {
                let (stream, addr) = match tcp.accept().await {
                    Ok(pair) => pair,
                    Err(e) => {
                        tracing::warn!(error = %e, "metrics port: accepting");
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        continue;
                    }
                };
                let config = match certs.config() {
                    Ok(config) => config,
                    Err(e) => {
                        tracing::warn!(error = %e, "metrics port: the machine's certificate");
                        continue;
                    }
                };
                let tx = tx.clone();
                let dir = certs.dir.clone();
                tokio::spawn(async move {
                    let handshake = TlsAcceptor::from(config).accept(stream);
                    match tokio::time::timeout(HANDSHAKE, handshake).await {
                        Ok(Ok(tls)) => {
                            if let Some(why) = revoked_client(&dir, &tls) {
                                tracing::warn!(peer = %addr, why, "metrics port: a revoked client certificate refused");
                                return;
                            }
                            let _ = tx.send((tls, addr)).await;
                        }
                        Ok(Err(e)) => {
                            tracing::debug!(peer = %addr, error = %e, "metrics port: a handshake refused")
                        }
                        Err(_) => {
                            tracing::debug!(peer = %addr, "metrics port: a handshake timed out")
                        }
                    }
                });
            }
        });
        Ok(Self { accepted, local })
    }
}

/// Why the client's certificate on `tls` must not pass, by the lists in
/// `dir`; `None` when it may (or when it does not parse: rustls verified
/// it against the CA, the lists cannot name it).
fn revoked_client(dir: &Path, tls: &TlsStream<TcpStream>) -> Option<String> {
    let first = tls.get_ref().1.peer_certificates()?.first()?;
    let cert = super::revoked::presented(first.as_ref())?;
    super::revoked::refused(dir, &cert).map(|why| {
        format!(
            "{why}: {} {} serial {}",
            cert.role, cert.machine, cert.serial
        )
    })
}

impl Listener for MtlsListener {
    type Io = TlsStream<TcpStream>;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        match self.accepted.recv().await {
            Some(pair) => pair,
            None => std::future::pending().await,
        }
    }

    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        Ok(self.local)
    }
}

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use logging::metrics::Metrics;
use prometheus_client::metrics::gauge::Gauge;
use prometheus_client::registry::Registry;
use testkit::tls::TestCa;
use tokio::net::TcpListener;

use logging::metrics::port::serve;

/// A directory of its own for a test, removed when it ends.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("qd-metrics-port-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Metrics whose registry holds `qd_test_gauge 7`.
fn metrics() -> Arc<Metrics> {
    let mut registry = Registry::default();
    let gauge: Gauge = Gauge::default();
    gauge.set(7);
    registry.register("qd_test_gauge", "A test's gauge.", gauge);
    Arc::new(Metrics::new("api", registry))
}

async fn listener() -> TcpListener {
    TcpListener::bind("127.0.0.1:0").await.unwrap()
}

/// A client trusting `ca`, presenting `identity` when given, that finds
/// `localhost` at `addr`.
fn client(ca: &TestCa, identity: Option<String>, addr: SocketAddr) -> reqwest::Client {
    let mut builder = reqwest::Client::builder()
        .resolve("localhost", addr)
        .add_root_certificate(reqwest::Certificate::from_pem(ca.pem.as_bytes()).unwrap());
    if let Some(pem) = identity {
        builder = builder.identity(reqwest::Identity::from_pem(pem.as_bytes()).unwrap());
    }
    builder.build().unwrap()
}

#[tokio::test]
async fn plain_http_answers_the_registry_and_nothing_else() {
    let addr = serve(listener().await, None, metrics()).unwrap();
    let answer = reqwest::get(format!("http://{addr}/metrics"))
        .await
        .unwrap();
    assert_eq!(answer.status(), 200);
    assert!(answer.headers()["content-type"]
        .to_str()
        .unwrap()
        .starts_with("text/plain; version=0.0.4"));
    let text = answer.text().await.unwrap();
    assert!(text.contains("qd_test_gauge 7"), "{text}");
    assert!(text.contains("process_resident_memory_bytes"), "{text}");
    let other = reqwest::get(format!("http://{addr}/")).await.unwrap();
    assert_eq!(other.status(), 404);
}

#[tokio::test]
async fn mutual_tls_asks_a_certificate_of_the_ca() {
    let ca = TestCa::new();
    let machine = ca.machine("app", "localhost");
    let certs = TempDir::new();
    std::fs::write(certs.0.join("ca.crt"), &ca.pem).unwrap();
    std::fs::write(certs.0.join("machine.pem"), machine.bundle()).unwrap();
    let addr = serve(listener().await, Some(certs.0.clone()), metrics()).unwrap();
    let url = format!("https://localhost:{}/metrics", addr.port());

    let alloy = client(&ca, Some(ca.machine("lake", "lake-1").bundle()), addr);
    let answer = alloy.get(&url).send().await.unwrap();
    assert_eq!(answer.status(), 200);
    assert!(answer.text().await.unwrap().contains("qd_test_gauge 7"));

    assert!(
        client(&ca, None, addr).get(&url).send().await.is_err(),
        "no client certificate"
    );
    let other = TestCa::new();
    let stranger = client(&ca, Some(other.machine("app", "app-1").bundle()), addr);
    assert!(
        stranger.get(&url).send().await.is_err(),
        "another CA's certificate"
    );
}

#[tokio::test]
async fn certificates_written_later_are_read_at_the_handshake() {
    let ca = TestCa::new();
    let certs = TempDir::new();
    let addr = serve(listener().await, Some(certs.0.clone()), metrics()).unwrap();
    let url = format!("https://localhost:{}/metrics", addr.port());
    let alloy = client(&ca, Some(ca.machine("app", "app-1").bundle()), addr);
    assert!(alloy.get(&url).send().await.is_err(), "no certificate yet");

    std::fs::write(certs.0.join("ca.crt"), &ca.pem).unwrap();
    std::fs::write(
        certs.0.join("machine.pem"),
        ca.machine("app", "localhost").bundle(),
    )
    .unwrap();
    let answer = alloy.get(&url).send().await.unwrap();
    assert_eq!(answer.status(), 200);
}

#[tokio::test]
async fn a_client_certificate_the_installation_revoked_is_refused() {
    let ca = TestCa::new();
    let certs = TempDir::new();
    std::fs::write(certs.0.join("ca.crt"), &ca.pem).unwrap();
    std::fs::write(
        certs.0.join("machine.pem"),
        ca.machine("app", "localhost").bundle(),
    )
    .unwrap();
    let addr = serve(listener().await, Some(certs.0.clone()), metrics()).unwrap();
    let url = format!("https://localhost:{}/metrics", addr.port());
    let lost = ca.machine("updater", "updater").bundle();
    let alloy = client(&ca, Some(ca.machine("lake", "lake-1").bundle()), addr);
    let first = client(&ca, Some(lost.clone()), addr);
    assert_eq!(
        first.get(&url).send().await.unwrap().status(),
        200,
        "no list yet"
    );

    // The updater signed again on the spot (a restored master): every
    // certificate of it that starts earlier is refused, others pass.
    std::fs::write(
        certs.0.join("revoked-before"),
        "# moments\nupdater updater 4000000000\n",
    )
    .unwrap();
    // A new connection (the lists are read at each one).
    let lost = client(&ca, Some(lost), addr);
    assert!(lost.get(&url).send().await.is_err(), "revoked");
    assert_eq!(alloy.get(&url).send().await.unwrap().status(), 200);
}

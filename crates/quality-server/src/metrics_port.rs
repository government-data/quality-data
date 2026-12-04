//! The API's metrics on a port of their own (decision 0093, point 3), for
//! the observability module's Alloy: `GET /metrics` answers the registry of
//! [`crate::metrics_wiring`] in the text format, every other path 404. The
//! listener is `logging::metrics::port`, shared with every service that
//! serves its metrics (decision 0102).
//!
//! - `QD_METRICS_ADDR` (`0.0.0.0:9464` in the package): where it listens.
//!   Unset or empty, no listener.
//! - `QD_METRICS_TLS_DIR` (`/run/qd-node`): the node agent's directory,
//!   `ca.crt` and `machine.pem`, read again whenever either changes; mutual
//!   TLS with a client certificate of the CA. `off` serves plain HTTP, for
//!   development only.

use std::path::PathBuf;
use std::sync::Arc;

use logging::metrics::Metrics;

/// Where the machine's certificate is when `QD_METRICS_TLS_DIR` is unset.
const TLS_DIR: &str = "/run/qd-node";

/// The listener of `QD_METRICS_ADDR`, if set, serving `metrics`; a
/// failure to listen is logged, the API goes on without it.
pub(crate) fn spawn(metrics: Arc<Metrics>) {
    logging::metrics::port::spawn_logged(metrics, PathBuf::from(TLS_DIR));
}

#[cfg(test)]
#[path = "metrics_port_tests.rs"]
mod tests;

//! The metrics every Rust service keeps (decision 0071, point 9, amended by
//! decision 0102): the API, the node agent and the orchestrator's services
//! each keep their counters in a `prometheus-client` [`Registry`] and serve
//! it in the text format on a labelled port ([`port`], feature `port`),
//! which the machine's Alloy scrapes. No service writes a metrics file.
//!
//! [`Metrics::render`] also carries the process's own two series,
//! `process_cpu_seconds_total` and `process_resident_memory_bytes`, with a
//! `service` label, as they always had.
//!
//! What goes in a registry is each service's own: a label takes a value
//! from a fixed list (a route's template, a job's kind), never a person's
//! or a path. [`samples`] reads a rendered text back, for the tests that
//! check it.

#[cfg(feature = "port")]
pub mod port;
mod process;
mod read;
#[cfg(feature = "port")]
pub mod revoked;

#[cfg(test)]
mod tests;

use std::time::Duration;

use prometheus_client::registry::Registry;

pub use read::{samples, Sample};

/// How often a service reads again the gauges it takes from elsewhere (the
/// queue, the machines).
pub const EVERY: Duration = Duration::from_secs(15);

type Refresh = Box<dyn Fn() + Send + Sync>;

/// One service's metrics.
pub struct Metrics {
    registry: Registry,
    refresh: Option<Refresh>,
}

impl std::fmt::Debug for Metrics {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Metrics").finish_non_exhaustive()
    }
}

impl Metrics {
    /// The metrics of `service` in `registry`; the process's own series are
    /// added to it.
    pub fn new(service: &str, mut registry: Registry) -> Self {
        registry.register_collector(Box::new(process::Process::new(service)));
        Self {
            registry,
            refresh: None,
        }
    }

    /// Something to run before each answer, to set the gauges read from
    /// elsewhere (a certificate's date).
    #[must_use]
    pub fn with_refresh(mut self, refresh: impl Fn() + Send + Sync + 'static) -> Self {
        self.refresh = Some(Box::new(refresh));
        self
    }

    /// The text format, as of now.
    pub fn render(&self) -> String {
        if let Some(refresh) = &self.refresh {
            refresh();
        }
        let mut text = String::new();
        // Writing to a String fails only if a metric's own encoding does.
        if let Err(e) = prometheus_client::encoding::text::encode(&mut text, &self.registry) {
            tracing::warn!("metrics: encoding: {e}");
        }
        text
    }
}

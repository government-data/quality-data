//! The quality server's metrics (decision 0071, points 8 and 9): the
//! requests by route template (`http_kit::metrics`), the queue's ready
//! jobs and the oldest's wait by kind (`quality::queue_ready`), the health
//! figures (`quality::health_metrics`, decision 0092: the queue by state,
//! the runs finished, the lake's last maintenance), and the process's CPU
//! and memory,
//! served on `QD_METRICS_ADDR` when set (`crate::metrics_port`, decisions
//! 0093 and 0102; no metrics file). No
//! use case or domain type sees any of it: the counting is in the
//! middleware, the queue's adapter and here.

use std::sync::Arc;

use http_kit::metrics::HttpMetrics;
use logging::metrics::{Metrics, EVERY};
use prometheus_client::registry::Registry;
use quality::health_metrics::{self, HealthGauges};
use quality::queue_ready::{self, QueueGauges};
use quality_store::PgPool;

/// The `service` of the process's series, as its log lines'.
const SERVICE: &str = "quality";

/// How many of [`EVERY`]'s ticks between two reads of the maintenance,
/// which scans the bundles of kind `maintain`: five minutes.
const MAINTENANCE_EVERY: u32 = 20;

/// `qd_machine_alerts_unknown_total` (decision 0072, point 11): the alerts
/// Grafana delivered of a machine unknown or retired. One per process, as
/// the registry: the alerts route counts into it ([`unknown_alerts`]) and
/// The registry with the request metrics and the queue's gauges, its port
/// opened (when `QD_METRICS_ADDR` is set), and the gauges read from the
/// queue every 15 seconds. Returns what the router's middleware counts
/// with.
pub(crate) fn start(pool: PgPool) -> HttpMetrics {
    let mut registry = Registry::default();
    let http = HttpMetrics::register(&mut registry);
    let queue = QueueGauges::register(&mut registry);
    let health = HealthGauges::register(&mut registry);
    quality::files_metrics::register(&mut registry);
    quality::load_watch_metrics::register(&mut registry);
    let served = Arc::new(Metrics::new(SERVICE, registry));
    // Its port, when QD_METRICS_ADDR names one.
    crate::metrics_port::spawn(served);
    spawn_health(pool.clone(), health);
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(EVERY);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut failing = false;
        loop {
            interval.tick().await;
            match read_queue(&pool).await {
                Ok(rows) => {
                    queue.set(&rows);
                    failing = false;
                }
                // Once until it works again: the queue's gauges keep their
                // last values meanwhile.
                Err(e) => {
                    if !failing {
                        tracing::warn!("metrics: reading the queue: {e}");
                    }
                    failing = true;
                }
            }
        }
    });
    http
}

/// The ready jobs.
async fn read_queue(
    pool: &PgPool,
) -> Result<Vec<queue_ready::Ready>, Box<dyn std::error::Error + Send + Sync>> {
    Ok(queue_ready::ready(pool).await?)
}

/// The health gauges read from the queue every tick and from the runs'
/// reports every [`MAINTENANCE_EVERY`] ticks, each failure logged once until
/// it works again; the gauges keep their last values meanwhile.
fn spawn_health(pool: PgPool, health: HealthGauges) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(EVERY);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let (mut queue_failing, mut maintenance_failing) = (false, false);
        let mut tick: u32 = 0;
        loop {
            interval.tick().await;
            tick = tick.wrapping_add(1);
            match health_metrics::queue(&pool).await {
                Ok(rows) => {
                    health.set_queue(&rows);
                    queue_failing = false;
                }
                Err(e) => {
                    if !queue_failing {
                        tracing::warn!("metrics: reading the queue's states: {e}");
                    }
                    queue_failing = true;
                }
            }
            if tick % MAINTENANCE_EVERY != 1 {
                continue;
            }
            // The loads' gauges from the newest loads kept (decision
            // 0115): after a restart, and for a load judged elsewhere.
            if let Err(e) = quality::load_watch_metrics::refresh(&pool).await {
                tracing::warn!("metrics: reading the loads: {e}");
            }
            match health_metrics::maintenance(&pool).await {
                Ok((gold, datasets)) => {
                    health.set_maintenance(gold, datasets);
                    maintenance_failing = false;
                }
                Err(e) => {
                    if !maintenance_failing {
                        tracing::warn!("metrics: reading the lake's maintenance: {e}");
                    }
                    maintenance_failing = true;
                }
            }
        }
    });
}

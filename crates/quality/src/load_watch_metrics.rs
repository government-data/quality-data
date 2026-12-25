//! The loads' volume as metrics (decision 0115): per series, its newest
//! load's rows (read, loaded, rejected), the band it was judged against,
//! whether it was out of range, and how long it took. Only the series of
//! mapped tables and sets, named by their source and table: no value of
//! the data.

use std::sync::atomic::AtomicU64;
use std::sync::LazyLock;

use prometheus_client::encoding::EncodeLabelSet;
use prometheus_client::metrics::family::Family;
use prometheus_client::metrics::gauge::Gauge;
use prometheus_client::registry::Registry;

#[derive(Debug, Clone, Hash, PartialEq, Eq, EncodeLabelSet)]
struct Series {
    source: String,
    table: String,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq, EncodeLabelSet)]
struct ByKind {
    source: String,
    table: String,
    kind: &'static str,
}

type FloatGauge = Gauge<f64, AtomicU64>;

static ROWS: LazyLock<Family<ByKind, Gauge>> = LazyLock::new(Family::default);
static LOW: LazyLock<Family<Series, FloatGauge>> = LazyLock::new(Family::default);
static HIGH: LazyLock<Family<Series, FloatGauge>> = LazyLock::new(Family::default);
static ANOMALY: LazyLock<Family<Series, Gauge>> = LazyLock::new(Family::default);
static SECONDS: LazyLock<Family<Series, FloatGauge>> = LazyLock::new(Family::default);

/// A series' newest load.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Newest {
    pub read: Option<i64>,
    pub loaded: i64,
    pub rejected: Option<i64>,
    /// The band; none while the series learns (both gauges then stay at
    /// their last values, or absent).
    pub band: Option<(f64, f64)>,
    pub out_of_range: bool,
    pub duration_ms: Option<i64>,
}

/// Sets the series' gauges to its newest load.
pub fn set(source: &str, table: &str, n: Newest) {
    let series = Series {
        source: source.into(),
        table: table.into(),
    };
    let kind = |kind: &'static str| ByKind {
        source: source.into(),
        table: table.into(),
        kind,
    };
    ROWS.get_or_create(&kind("loaded")).set(n.loaded);
    if let Some(v) = n.read {
        ROWS.get_or_create(&kind("read")).set(v);
    }
    if let Some(v) = n.rejected {
        ROWS.get_or_create(&kind("rejected")).set(v);
    }
    if let Some((low, high)) = n.band {
        LOW.get_or_create(&series).set(low);
        HIGH.get_or_create(&series).set(high);
    }
    ANOMALY
        .get_or_create(&series)
        .set(i64::from(n.out_of_range));
    if let Some(ms) = n.duration_ms {
        #[allow(clippy::cast_precision_loss)]
        SECONDS.get_or_create(&series).set(ms as f64 / 1000.0);
    }
}

/// Registers them.
pub fn register(registry: &mut Registry) {
    registry.register(
        "qd_load_rows",
        "Rows of a series' newest load, by source, table and kind (read, loaded, rejected).",
        ROWS.clone(),
    );
    registry.register(
        "qd_load_expected_low",
        "The lowest rows a series' newest load was expected to bring.",
        LOW.clone(),
    );
    registry.register(
        "qd_load_expected_high",
        "The most rows a series' newest load was expected to bring.",
        HIGH.clone(),
    );
    registry.register(
        "qd_load_anomaly",
        "Whether a series' newest load was out of its expected range (1) or not (0).",
        ANOMALY.clone(),
    );
    registry.register(
        "qd_load_duration_seconds",
        "How long a series' newest load took.",
        SECONDS.clone(),
    );
}

/// Every series' gauges from its newest load kept: after a restart.
pub async fn refresh(pool: &sqlx::PgPool) -> Result<usize, sqlx::Error> {
    let rows = crate::load_watch_store::newest(pool).await?;
    for (source, table, r) in &rows {
        set(
            source,
            table,
            Newest {
                read: r.rows_read,
                loaded: r.rows_loaded,
                rejected: r.rows_rejected,
                band: r.expected_low.zip(r.expected_high),
                out_of_range: matches!(r.verdict.as_str(), "anomaly" | "level_shift"),
                duration_ms: r.duration_ms,
            },
        );
    }
    Ok(rows.len())
}

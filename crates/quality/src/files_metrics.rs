//! A file source's metrics (decision 0114, checklist point 7): files
//! landed and converted, rows rejected and the time a conversion took, by
//! source (a name an administrator chose, never a file's or a value).

use std::sync::LazyLock;

use prometheus_client::encoding::EncodeLabelSet;
use prometheus_client::metrics::counter::Counter;
use prometheus_client::metrics::family::Family;
use prometheus_client::metrics::histogram::Histogram;
use prometheus_client::registry::Registry;

#[derive(Debug, Clone, Hash, PartialEq, Eq, EncodeLabelSet)]
struct BySource {
    source: String,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq, EncodeLabelSet)]
struct ByOutcome {
    source: String,
    outcome: String,
}

static LANDED: LazyLock<Family<BySource, Counter>> = LazyLock::new(Family::default);
static CONVERTED: LazyLock<Family<ByOutcome, Counter>> = LazyLock::new(Family::default);
static REJECTED: LazyLock<Family<BySource, Counter>> = LazyLock::new(Family::default);
static CONVERT_SECONDS: LazyLock<Histogram> =
    LazyLock::new(|| Histogram::new([0.1, 0.5, 1.0, 5.0, 15.0, 60.0, 300.0, 900.0]));

/// A file landed on `source`.
pub fn landed(source: &str) {
    LANDED
        .get_or_create(&BySource {
            source: source.into(),
        })
        .inc();
}

/// A file of `source` converted (`done`), failed its layout (`mismatch`)
/// or could not be read (`failed`), in `seconds`, with `rejected` rows.
pub fn converted(source: &str, outcome: &'static str, seconds: f64, rejected: u64) {
    CONVERTED
        .get_or_create(&ByOutcome {
            source: source.into(),
            outcome: outcome.into(),
        })
        .inc();
    REJECTED
        .get_or_create(&BySource {
            source: source.into(),
        })
        .inc_by(rejected);
    CONVERT_SECONDS.observe(seconds);
}

/// Registers them.
pub fn register(registry: &mut Registry) {
    registry.register(
        "quality_files_landed",
        "Files landed, by source.",
        LANDED.clone(),
    );
    registry.register(
        "quality_files_converted",
        "Files converted, by source and outcome.",
        CONVERTED.clone(),
    );
    registry.register(
        "quality_rows_rejected",
        "Rows of files sent to the rejects, by source.",
        REJECTED.clone(),
    );
    registry.register(
        "quality_convert_seconds",
        "How long a file's conversion took.",
        CONVERT_SECONDS.clone(),
    );
}

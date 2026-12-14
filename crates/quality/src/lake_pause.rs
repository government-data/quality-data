//! Whether the lake's writes pause now (core decision 0110): the lake's
//! one-time move into pools pauses writes for its last moment, and a pool
//! leaving a lake of pools pauses them while its catalog is made again (a
//! minute or two). Meanwhile a job that writes the lake is not handed to a
//! runner (its bundle answers 503 `lake_moving`: the runner repeats the
//! run as for any service that does not answer) and a schedule's fire of a
//! cut is answered 425 (kept due, asked again).
//!
//! The server reads the core's `GET /v1/lake/move` every few seconds
//! ([`set`]); an answer older than [`FRESH_SECS`] counts as no pause, so a
//! core that stops answering never holds the platform's work.

use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};

/// The class a refused job or fire carries.
pub const CLASS: &str = "lake_moving";

/// How long an answer counts.
pub const FRESH_SECS: i64 = 60;

static PAUSED: AtomicBool = AtomicBool::new(false);
static READ_AT: AtomicI64 = AtomicI64::new(0);

/// The core's answer now.
pub fn set(paused: bool) {
    PAUSED.store(paused, Ordering::SeqCst);
    READ_AT.store(chrono::Utc::now().timestamp(), Ordering::SeqCst);
}

/// Whether writes pause now, from an answer read within [`FRESH_SECS`].
pub fn paused() -> bool {
    let fresh = chrono::Utc::now().timestamp() - READ_AT.load(Ordering::SeqCst) <= FRESH_SECS;
    fresh && PAUSED.load(Ordering::SeqCst)
}

/// Whether a job of `kind` writes the lake (gold's readers and writers,
/// bronze and silver's).
pub fn writes_lake(kind: &str) -> bool {
    crate::gold_install::NEEDS_GOLD.contains(&kind) || kind == crate::gold_install::KIND
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pause_counts_while_fresh() {
        set(true);
        assert!(paused());
        READ_AT.store(
            chrono::Utc::now().timestamp() - FRESH_SECS - 1,
            Ordering::SeqCst,
        );
        assert!(!paused(), "an old answer holds nothing");
        set(false);
        assert!(!paused());
        assert!(writes_lake("evaluate") && !writes_lake("tables"));
    }
}

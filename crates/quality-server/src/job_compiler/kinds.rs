//! What the compiler asks a source's kind (decision 0114, Phase 0): its
//! answers in the types the engine's jobs take. Pure; the compiler reads
//! the source's driver and acts on them.

use quality::bundle_api::CompileRefused;
use quality::source_kind::{self, kind, Dialect, SourceKind};

/// The source kind of a driver read from a source's row, if any.
fn of(driver: Option<&str>) -> Option<&'static dyn SourceKind> {
    driver.and_then(kind)
}

/// Whether a source's listing also names the other databases its login
/// may read (decision 0108).
pub(super) fn lists_databases(driver: &str) -> bool {
    kind(driver).is_some_and(SourceKind::lists_databases)
}

/// The query that tells which engine a source of this driver reaches, if
/// its kind has one.
pub(super) fn engine_identity(driver: &str) -> Option<&'static str> {
    kind(driver).and_then(SourceKind::engine_identity)
}

/// The question a source's listing asks of which engine it reaches: with
/// its own listing only (`own`), and not once it could not be read (best
/// effort, migration 0037).
pub(super) async fn engine_question(
    pool: &quality_store::PgPool,
    (source, own): (&str, bool),
    driver: &str,
) -> Result<Option<&'static str>, sqlx::Error> {
    if !own || !quality::source_engine_store::asks(pool, source).await? {
        return Ok(None);
    }
    Ok(engine_identity(driver))
}

/// The engine a `fingerprint` job reads the source with; refused for a
/// kind that has none.
pub(super) fn fingerprint_engine(
    driver: Option<&str>,
) -> Result<quality_jobs::Engine, CompileRefused> {
    match of(driver).and_then(SourceKind::fingerprint) {
        Some(Dialect::SqlServer) => Ok(quality_jobs::Engine::SqlServer),
        Some(Dialect::Postgres) => Ok(quality_jobs::Engine::Postgres),
        None => Err(CompileRefused("fingerprint_not_supported")),
    }
}

/// A `cdc` source's change log, through the dataset's `slot`.
pub(super) fn change_log<'a>(
    driver: Option<&str>,
    slot: &'a str,
) -> Result<quality_rules_trino::ChangeLog<'a>, CompileRefused> {
    match of(driver).and_then(SourceKind::change_log) {
        Some(source_kind::ChangeLog::ChangeTracking) => {
            Ok(quality_rules_trino::ChangeLog::ChangeTracking)
        }
        Some(source_kind::ChangeLog::LogicalDecoding) => {
            Ok(quality_rules_trino::ChangeLog::LogicalDecoding { slot })
        }
        None => Err(CompileRefused("cdc_not_supported")),
    }
}

/// The counter an `upsert` by version reads in a column Trino lists as
/// `ty`; an integer whatever the driver when there is no kind of it.
pub(super) fn version_counter(
    driver: Option<&str>,
    ty: &str,
) -> Option<source_kind::VersionCounter> {
    match of(driver) {
        Some(k) => k.version_counter(ty),
        None => source_kind::increasing(ty),
    }
}

#[cfg(test)]
mod tests;

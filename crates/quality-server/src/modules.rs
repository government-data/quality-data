//! The quality module as this server mounts it, and its migrations on its
//! own PostgreSQL database (decision 0107): the server is the module's
//! composition root, as the core's `server` was before the split.
//!
//! What the module took from the core in process (the OIDC provider that
//! signed its bundles and tokens, the lake, the audit log, the people's
//! accounts and the mail) is not wired here: it comes back as calls to the
//! core's API with the module's machine client (decision 0107, step 3).
//! Until then the routes that need it are not served.

use std::sync::Arc;

use contracts::{MigrationReport, ModuleRegistry};
use quality::module::QualityModule;
use quality::proposal::Patterns;
use quality::source_store::Sealer;
use quality_store::module_migrations::PgModuleMigrator;
use quality_store::{PgPool, SecretBox};

use crate::catalog_wiring::DoltSnapshots;

/// The module as its schema: what `migrate` and `init` need.
pub(crate) fn registry() -> ModuleRegistry {
    ModuleRegistry::new().register(QualityModule::default())
}

/// The module with the services its routes use: the sources' secrets
/// sealed with the module's key, the catalog on Dolt (`DOLT_URL`) for the
/// drafts, the rules and the configuration releases.
pub(crate) fn serving(
    pool: &PgPool,
    secret_box: SecretBox,
    dolt: Option<Arc<DoltSnapshots>>,
) -> Result<ModuleRegistry, Box<dyn std::error::Error>> {
    let catalog = dolt
        .clone()
        .map(|d| d as Arc<dyn quality::catalog::Catalog>);
    let quality = QualityModule::default()
        .with_sources(pool.clone(), Arc::new(BoxSealer(secret_box)), catalog)
        .with_patterns(semantic_patterns()?);
    let quality = match dolt {
        Some(d) => quality
            .with_drafts(d.clone() as Arc<dyn quality::draft_api::DraftCatalog>)
            .with_releases(
                d as Arc<dyn quality::config_release::flow::ReleaseCatalog>,
                quality::config_release::ReleaseStore::new(pool.clone()),
            ),
        None => quality,
    };
    Ok(ModuleRegistry::new().register(quality))
}

/// An installation's own semantic patterns (decision 0090, ruling 41):
/// `QUALITY_SEMANTIC_PATTERNS` (or its `_FILE`): a JSON object with the ones
/// it changes (`email`, `mobile`, `document`, `date`, `number`, `flag`); the
/// rest are Colombia's. Each must be a valid RE2 pattern, or the server
/// does not start.
fn semantic_patterns() -> Result<Patterns, Box<dyn std::error::Error>> {
    patterns_from(quality_store::key_from_env("QUALITY_SEMANTIC_PATTERNS")?)
}

fn patterns_from(json: Option<String>) -> Result<Patterns, Box<dyn std::error::Error>> {
    let Some(json) = json else {
        return Ok(Patterns::default());
    };
    let patterns: Patterns =
        serde_json::from_str(&json).map_err(|e| format!("QUALITY_SEMANTIC_PATTERNS: {e}"))?;
    if let Some(kind) = patterns.refused() {
        return Err(format!("QUALITY_SEMANTIC_PATTERNS: {kind} is not a valid RE2 pattern").into());
    }
    Ok(patterns)
}

/// The sources' secrets sealed with the module's key (its `sealing-key`
/// secret), as the core seals its settings with its own.
struct BoxSealer(SecretBox);

impl Sealer for BoxSealer {
    fn seal(&self, plain: &str) -> Result<String, String> {
        self.0.encrypt(plain)
    }

    fn open(&self, sealed: &str) -> Result<String, String> {
        self.0.decrypt(sealed)
    }
}

/// Applies the module's migrations: refuses to start if one already
/// applied has changed.
pub(crate) async fn migrate(
    modules: &ModuleRegistry,
    pool: &PgPool,
) -> Result<MigrationReport, Box<dyn std::error::Error>> {
    let mut migrator = PgModuleMigrator::load(pool).await?;
    migrator.verify(modules.modules().iter().flat_map(|m| {
        m.migrations()
            .into_iter()
            .map(move |mig| (format!("{}::{}", m.name(), mig.name), mig.sql))
    }))?;
    let report = modules.run_migrations(&mut migrator)?;
    migrator.run(pool).await?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_installations_patterns_must_be_valid_re2() {
        assert_eq!(patterns_from(None).unwrap(), Patterns::default());
        let mobile = patterns_from(Some(r#"{ "mobile": "9\\d{8}" }"#.into())).unwrap();
        assert_eq!(
            (mobile.mobile.as_str(), mobile.email),
            (r"9\d{8}", Patterns::default().email)
        );
        for bad in [
            r#"{ "mobile": "(unclosed" }"#,
            r#"{ "mobile": " " }"#,
            r#"{ "phone": "x" }"#,
            "not json",
        ] {
            assert!(patterns_from(Some(bad.into())).is_err(), "{bad}");
        }
    }
}

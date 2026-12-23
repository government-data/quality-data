//! An `install` job's bundle (decision 0090, step 14; the ruling of
//! 2026-12-01 on gap B): gold's schemas, tables and views, the scratch and
//! counts tables and the findings key's table, each of which can run
//! twice, then the findings key's one row, written only while there is
//! none. It runs as `qd-admin`, whose token the core gives only to a run
//! of this pinned bundle; the key comes from the run's secrets channel
//! into the `{{findings_key}}` placeholder, never in the bundle.

use std::collections::BTreeMap;

use quality::bundle::{Bundle, PlaceholderType};
use quality::layers_bucket::{relocate, Catalogs, Placement};
use quality_rules_trino as trino;

use crate::steps::Steps;
use crate::{CompileError, Job};

/// The placeholder the findings key fills.
pub const FINDINGS_KEY: &str = "findings_key";

/// A layers bucket in an install (decision 0114, layers per bucket): its
/// name, and whether its catalogs are made again (its key's revision, or
/// the catalogs' settings, changed since the last install done).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayersBucket {
    pub bucket: String,
    pub recreate: bool,
}

/// The install's bundle: each layers bucket's catalogs, then on every
/// bucket gold lives in (`qd-lake` first, then each layers bucket, each
/// with its own named catalogs: core decision 0112's amendment) gold's
/// tables, `qd-lake`'s shared schemas, every bucket's `current_run`, then
/// every bucket's other views, each reading every bucket's rows,
/// `install_1`…`install_<n>`, then `findings_key`. A bucket's key fills
/// `layers_<i>_access` / `layers_<i>_secret` (`i` from 1, in the order
/// given).
pub fn install(job: &Job<'_>, layers: &[LayersBucket]) -> Result<Bundle, CompileError> {
    let mut steps = Steps::default();
    let mut all = Vec::new();
    let mut buckets = vec![Catalogs::platform()];
    for (i, l) in layers.iter().enumerate() {
        let (access, secret) = trino::layer_key_names(i + 1);
        all.extend(trino::layer_catalogs(
            &l.bucket, &access, &secret, l.recreate,
        )?);
        steps.text_placeholder(&access, PlaceholderType::Secret);
        steps.text_placeholder(&secret, PlaceholderType::Secret);
        buckets.push(
            Catalogs::of(Some(&l.bucket)).ok_or(CompileError::Incomplete("bucket_not_layers"))?,
        );
    }
    for c in &buckets {
        all.extend(on(c, trino::install_gold_tables()));
    }
    all.extend(on(&Catalogs::platform(), trino::install_shared()));
    for c in &buckets {
        all.extend(on(c, trino::install_current_run(&buckets)));
    }
    for c in &buckets {
        all.extend(on(c, trino::install_views(&buckets)));
    }
    for (i, s) in all.into_iter().enumerate() {
        steps.done(format!("install_{}", i + 1), s);
    }
    steps.text_placeholder(FINDINGS_KEY, PlaceholderType::Key);
    let key = trino::findings_key_insert(FINDINGS_KEY)?;
    steps.insert(
        FINDINGS_KEY.into(),
        on(&Catalogs::platform(), vec![key]).remove(0),
    );
    Ok(job.bundle(steps))
}

/// `statements` moved to `bucket`'s catalogs.
fn on(bucket: &Catalogs, statements: Vec<trino::Statement>) -> Vec<trino::Statement> {
    let place = Placement {
        own: bucket.clone(),
        others: BTreeMap::new(),
    };
    statements
        .into_iter()
        .map(|s| trino::Statement {
            sql: relocate(&s.sql, &place),
        })
        .collect()
}

/// A digest of a layers bucket's catalogs' settings: a change makes every
/// bucket's catalogs again at the next install
/// ([`quality::layers_install::recreate`]).
pub fn layers_layout() -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for s in trino::layer_catalogs("layout", "a", "b", false).unwrap_or_default() {
        for b in s.sql.bytes().chain(b"\n".iter().copied()) {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    }
    format!("{hash:016x}")
}

/// The compiler and a digest of gold's install statements: what gold is
/// installed for, so a table or view added to gold (decision 0095's
/// `dimension_values`) installs again without a new version.
pub fn gold_layout() -> String {
    // FNV-1a, 64 bits: stable across builds and platforms.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    // As moved to `qd-lake`'s named catalogs: a change of their names
    // installs again (core decision 0112's amendment of 2026-12-23).
    for s in on(&Catalogs::platform(), trino::install()) {
        for b in s.sql.bytes().chain(b"\n".iter().copied()) {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    }
    format!("{} gold-{hash:016x}", crate::COMPILER_VERSION)
}

#[cfg(test)]
mod tests {
    use super::*;
    use quality::bundle::{fill, Expect, RunAs};

    #[test]
    fn the_gold_layout_names_the_compiler_and_the_install() {
        let layout = gold_layout();
        assert!(layout.starts_with(crate::COMPILER_VERSION));
        assert_eq!(layout, gold_layout(), "stable");
        assert_eq!(
            layout.len(),
            crate::COMPILER_VERSION.len() + " gold-".len() + 16
        );
    }

    fn job(kind: &str) -> Job<'_> {
        Job {
            run: "0b9c6a1e-0000-4000-8000-000000000061",
            kind,
            dataset: None,
            cut: None,
            attempt: 1,
            run_seq: None,
            catalog_commit: None,
        }
    }

    #[test]
    fn gold_is_made_then_the_key_written_from_its_placeholder() {
        let b = install(&job("install"), &[]).unwrap();
        assert!(b.well_formed());
        let n = b.statements.len();
        assert_eq!(n, trino::install().len() + 1);
        assert!(b.statements[..n - 1]
            .iter()
            .all(|s| s.expects == Expect::Done && s.run_as == RunAs::Job));
        let key = &b.statements[n - 1];
        assert_eq!(key.id, FINDINGS_KEY);
        assert!(matches!(key.expects, Expect::Count { .. }));
        assert_eq!(b.placeholders[0].ty, PlaceholderType::Key);
        let hex = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";
        let filled = fill(&key.sql, &[(&b.placeholders[0], hex)]).unwrap();
        assert!(filled.contains(&format!("SELECT X'{hex}' WHERE NOT EXISTS")));
        assert!(fill(&key.sql, &[(&b.placeholders[0], "zz")]).is_none());
        assert!(
            !install(&job("evaluate"), &[]).unwrap().well_formed(),
            "install only"
        );
    }

    #[test]
    fn each_layers_bucket_gets_its_catalogs_and_gold_before_the_unions() {
        let layers = [
            LayersBucket {
                bucket: "datos-a".into(),
                recreate: false,
            },
            LayersBucket {
                bucket: "datos-b".into(),
                recreate: true,
            },
        ];
        let b = install(&job("install"), &layers).unwrap();
        assert!(b.well_formed());
        let sql: Vec<&str> = b.statements.iter().map(|s| s.sql.as_str()).collect();
        let at = |needle: &str| sql.iter().position(|s| s.contains(needle)).unwrap();
        assert!(sql[0].starts_with("CREATE CATALOG IF NOT EXISTS \"lake_datos_a\""));
        assert!(sql.contains(&"DROP CATALOG IF EXISTS \"gold_datos_b\""));
        assert!(at("CREATE SCHEMA IF NOT EXISTS \"lake_datos_a\".\"quality_gold\"") > 2);
        assert!(at("CREATE SCHEMA IF NOT EXISTS \"lake_qd_lake\".\"quality_gold\"") > 2);
        // Every bucket's tables before any view, every current run before
        // any other view; each view reads every bucket's tables.
        let first_view = sql
            .iter()
            .position(|s| s.contains("CREATE OR REPLACE VIEW"))
            .unwrap();
        let last_table = sql
            .iter()
            .rposition(|s| s.starts_with("CREATE TABLE"))
            .unwrap();
        assert!(last_table < first_view);
        let other_views = at("\"quality_gold\".\"v_run_summary\"");
        for c in ["lake_qd_lake", "lake_datos_a", "lake_datos_b"] {
            let run = at(&format!(
                "CREATE OR REPLACE VIEW \"{c}\".\"quality_gold\".\"current_run\""
            ));
            assert!(run < other_views);
            for g in ["gold_qd_lake", "gold_datos_a", "gold_datos_b"] {
                assert!(sql[run].contains(&format!("\"{g}\".\"quality_gold\".\"run_summary\"")));
            }
        }
        // No neutral catalog reaches Trino.
        assert!(!sql.iter().any(|s| s.contains("\"lake\".")
            || s.contains("\"lake_maint\".")
            || s.contains("\"gold\".")));
        // The shared schemas are made once, in qd-lake.
        assert_eq!(
            sql.iter()
                .filter(|s| s.contains("quality_scratch\""))
                .count(),
            2
        );
        assert!(!sql
            .iter()
            .any(|s| s.contains("\"lake_datos_a\".\"quality_scratch\"")));
        let names: Vec<&str> = b.placeholders.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "layers_1_access",
                "layers_1_secret",
                "layers_2_access",
                "layers_2_secret",
                FINDINGS_KEY
            ]
        );
        let key = b
            .placeholders
            .iter()
            .find(|p| p.name == "layers_2_secret")
            .unwrap();
        let cat = b
            .statements
            .iter()
            .find(|s| s.sql.contains("{{layers_2_secret}}"))
            .unwrap();
        let access = b
            .placeholders
            .iter()
            .find(|p| p.name == "layers_2_access")
            .unwrap();
        let filled = fill(&cat.sql, &[(access, "AKIAX"), (key, "s3cr/t+=")]).unwrap();
        assert!(filled.contains("\"s3.aws-secret-key\" = 's3cr/t+='"));
        assert!(fill(&cat.sql, &[(access, "AKIAX"), (key, "it's")]).is_none());
    }
}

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

/// The install's bundle: each layers bucket's catalogs and gold (moved to
/// its catalogs), then `qd-lake`'s gold, whose views read every bucket's
/// beside its own, `install_1`…`install_<n>`, then `findings_key`. A
/// bucket's key fills `layers_<i>_access` / `layers_<i>_secret` (`i` from
/// 1, in the order given).
pub fn install(job: &Job<'_>, layers: &[LayersBucket]) -> Result<Bundle, CompileError> {
    let mut steps = Steps::default();
    let mut all = Vec::new();
    let mut golds = Vec::new();
    for (i, l) in layers.iter().enumerate() {
        let (access, secret) = trino::layer_key_names(i + 1);
        all.extend(trino::layer_catalogs(
            &l.bucket, &access, &secret, l.recreate,
        )?);
        steps.text_placeholder(&access, PlaceholderType::Secret);
        steps.text_placeholder(&secret, PlaceholderType::Secret);
        let own =
            Catalogs::of(Some(&l.bucket)).ok_or(CompileError::Incomplete("bucket_not_layers"))?;
        let place = Placement {
            own: own.clone(),
            others: BTreeMap::new(),
        };
        all.extend(trino::install_gold().into_iter().map(|s| trino::Statement {
            sql: relocate(&s.sql, &place),
        }));
        golds.push(own.gold);
    }
    all.extend(trino::install_for(&golds));
    for (i, s) in all.into_iter().enumerate() {
        steps.done(format!("install_{}", i + 1), s);
    }
    steps.text_placeholder(FINDINGS_KEY, PlaceholderType::Key);
    steps.insert(
        FINDINGS_KEY.into(),
        trino::findings_key_insert(FINDINGS_KEY)?,
    );
    Ok(job.bundle(steps))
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
    for s in trino::install() {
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
        let union = at("UNION ALL SELECT dataset, cut, run_id FROM \"gold_datos_b\".\"quality_gold\".\"current_run\"");
        assert!(
            union > at("CREATE OR REPLACE VIEW \"lake_datos_b\".\"quality_gold\".\"current_run\"")
        );
        assert!(sql[union]
            .starts_with("CREATE OR REPLACE VIEW \"lake\".\"quality_gold\".\"current_run\""));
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

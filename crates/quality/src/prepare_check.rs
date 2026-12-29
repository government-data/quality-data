//! A cut's prepare run whatever its fingerprint when its tables are not in
//! the lake (decision 0090, point 2; ruling 66). The orchestrator skips a
//! setup step whose fingerprint it last saw succeed, and cannot see the
//! lake; a dataset's bronze or silver table gone some other way than a
//! deletion that asks it to forget ([`crate::setup_forgets`]) would leave
//! every cut failing on a missing schema. So, before a cut's chain starts,
//! its bronze (and silver) table is looked up; a missing one takes the
//! prepare's setup off, so it runs. A lake that does not answer keeps the
//! setup as it was.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use crate::lake::TableCatalog;
use crate::layers_bucket::PLATFORM;
use crate::mapping::Mapping;
use crate::schedules_api::Step;

/// The lake's table catalog, set once at start.
static LAKE: OnceLock<Arc<dyn TableCatalog>> = OnceLock::new();

/// The longest a lookup is waited for before the setup is kept.
const LOOKUP: Duration = Duration::from_secs(5);

/// Sets the lake the check reads (once; later calls are ignored).
pub fn install(lake: Arc<dyn TableCatalog>) {
    let _ = LAKE.set(lake);
}

/// The tables a cut's prepare makes: bronze's, and silver's when it has
/// one, each `(namespace, table)`.
#[must_use]
pub fn tables(mapping: &Mapping) -> Vec<(String, String)> {
    let mut t = vec![crate::layers::bronze(mapping)];
    t.extend(crate::layers::silver(mapping));
    t
}

/// Takes the prepare's setup off `steps` when one of `mapping`'s tables is
/// not in its bucket, so the orchestrator runs it.
pub async fn check(mapping: &Mapping, steps: &mut [Step]) {
    let Some(lake) = LAKE.get() else { return };
    check_with(lake.as_ref(), mapping, steps).await;
}

/// [`check`] against `lake`.
pub async fn check_with(lake: &dyn TableCatalog, mapping: &Mapping, steps: &mut [Step]) {
    let Some(step) = steps
        .iter_mut()
        .find(|s| s.kind == "prepare" && s.setup.is_some())
    else {
        return;
    };
    let warehouse = mapping.bucket.as_deref().unwrap_or(PLATFORM);
    for (namespace, table) in tables(mapping) {
        let found = tokio::time::timeout(LOOKUP, lake.table_prefix(warehouse, &namespace, &table));
        match found.await {
            Ok(Ok(Some(_))) => {}
            Ok(Ok(None)) => {
                tracing::info!(
                    dataset = mapping.dataset.value,
                    table = %format!("{namespace}.{table}"),
                    bucket = warehouse,
                    "a table of the dataset is not in the lake: its cut prepares it again"
                );
                step.setup = None;
                return;
            }
            Ok(Err(e)) => {
                tracing::debug!(
                    dataset = mapping.dataset.value,
                    "prepare check: the lake: {e}"
                );
                return;
            }
            Err(_) => {
                tracing::debug!(
                    dataset = mapping.dataset.value,
                    "prepare check: the lake did not answer"
                );
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::sync::Mutex;

    use async_trait::async_trait;

    use super::*;
    use crate::schedules_api::cut_steps;

    #[derive(Default)]
    struct Lake {
        tables: HashSet<(String, String, String)>,
        failing: bool,
        asked: Mutex<Vec<String>>,
    }

    #[async_trait]
    impl TableCatalog for Lake {
        async fn ensure_namespace(&self, _: &str, _: &str) -> Result<(), String> {
            Ok(())
        }
        async fn tables(&self, _: &str, _: &str) -> Result<Vec<String>, String> {
            Ok(Vec::new())
        }
        async fn table_prefix(
            &self,
            warehouse: &str,
            namespace: &str,
            table: &str,
        ) -> Result<Option<String>, String> {
            self.asked
                .lock()
                .unwrap()
                .push(format!("{warehouse}/{namespace}.{table}"));
            if self.failing {
                return Err("down".into());
            }
            Ok(self
                .tables
                .contains(&(warehouse.into(), namespace.into(), table.into()))
                .then(|| "tables/x".into()))
        }
        async fn drop_table(&self, _: &str, _: &str, _: &str) -> Result<bool, String> {
            Ok(false)
        }
    }

    fn mapping(bucket: &str) -> Mapping {
        Mapping::parse(&format!(
            "dataset: loans\nsource: loans\nbucket: {bucket}\nfields:\n  Code: {{ column: code, type: text }}\n"
        ))
        .unwrap()
    }

    fn has_setup(steps: &[Step]) -> bool {
        steps[0].setup.is_some()
    }

    #[tokio::test]
    async fn present_tables_keep_the_setup_and_a_missing_one_takes_it_off() {
        let m = mapping("datos-a");
        let both = Lake {
            tables: [
                ("datos-a".into(), "loans_bronze".into(), "loans".into()),
                ("datos-a".into(), "loans_silver".into(), "loans".into()),
            ]
            .into(),
            ..Lake::default()
        };
        let mut steps = cut_steps("loans", "2026-12-28", &m, false);
        check_with(&both, &m, &mut steps).await;
        assert!(has_setup(&steps));
        assert_eq!(
            *both.asked.lock().unwrap(),
            ["datos-a/loans_bronze.loans", "datos-a/loans_silver.loans"]
        );

        let bronze_only = Lake {
            tables: [("datos-a".into(), "loans_bronze".into(), "loans".into())].into(),
            ..Lake::default()
        };
        let mut steps = cut_steps("loans", "2026-12-28", &m, false);
        check_with(&bronze_only, &m, &mut steps).await;
        assert!(!has_setup(&steps), "silver gone: prepared again");

        let mut steps = cut_steps("loans", "2026-12-28", &m, false);
        check_with(&Lake::default(), &m, &mut steps).await;
        assert!(!has_setup(&steps), "made again after a deletion");
    }

    #[tokio::test]
    async fn a_lake_that_fails_keeps_the_setup() {
        let m = mapping("qd-lake");
        let lake = Lake {
            failing: true,
            ..Lake::default()
        };
        let mut steps = cut_steps("loans", "2026-12-28", &m, false);
        check_with(&lake, &m, &mut steps).await;
        assert!(has_setup(&steps));
        assert_eq!(*lake.asked.lock().unwrap(), ["qd-lake/loans_bronze.loans"]);
    }
}

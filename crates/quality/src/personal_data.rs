//! Who sees personal data whole (decision 0064): `quality:ViewPersonalData`
//! is checked on the dataset, `pipeline/<dataset>`, everywhere. The records
//! of a source's table need it on every dataset that reads the table; a
//! console statement on every dataset its run could read (the engine masks
//! the others, the ruling of 2026-12-20); a table no dataset reads, and a
//! run that could read none, on every dataset.

use contracts::Caller;

use crate::catalog::{Catalog, DatasetMapping};
use crate::mapping::Mapping;
use crate::rule_test::PERSONAL;

/// Whether `caller` sees personal data of every dataset, those to come
/// included: allowed on all, denied on none.
pub fn on_every_dataset(caller: &Caller) -> bool {
    caller.can_every(PERSONAL, "pipeline")
}

/// Whether `caller` sees, now, personal data of every one of `datasets`,
/// the datasets a console run could read (its job's `datasets`): of each
/// the run read whatever Trino did not mask, and Trino masked the source
/// columns of those whose personal data the asker could not see. With none
/// named, as [`on_every_dataset`].
pub fn on_datasets(caller: &Caller, datasets: &[String]) -> bool {
    if datasets.is_empty() {
        return on_every_dataset(caller);
    }
    datasets
        .iter()
        .all(|d| caller.can(PERSONAL, &format!("pipeline/{d}")))
}

/// The datasets whose mapping on `main` reads `source`'s `table`; `None`
/// if a mapping does not parse, so it cannot say. A table is matched by
/// its last part, case ignored: a mapping that may read it counts.
pub fn readers(mappings: &[DatasetMapping], source: &str, table: &str) -> Option<Vec<String>> {
    let name = |t: &str| t.rsplit('.').next().unwrap_or(t).to_lowercase();
    let mut datasets = Vec::new();
    for m in mappings {
        let from = Mapping::parse(&m.yaml).ok()?.from;
        if from.is_some_and(|f| f.value.source == source && name(&f.value.table) == name(table)) {
            datasets.push(m.dataset.clone());
        }
    }
    Some(datasets)
}

/// Whether `caller` sees the values of `source`'s `table`: with the
/// permission on every dataset that reads it, or on every dataset when
/// none does or the catalog cannot say.
pub async fn sees_table(
    caller: &Caller,
    catalog: Option<&dyn Catalog>,
    source: &str,
    table: &str,
) -> bool {
    let mappings = match catalog {
        Some(catalog) => catalog.mappings().await.map_err(|e| {
            tracing::error!("personal data: catalog: {e}");
        }),
        _ => Err(()),
    };
    match mappings.ok().and_then(|m| readers(&m, source, table)) {
        Some(datasets) if !datasets.is_empty() => datasets
            .iter()
            .all(|d| caller.can(PERSONAL, &format!("pipeline/{d}"))),
        _ => on_every_dataset(caller),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mapping(dataset: &str, from: &str) -> DatasetMapping {
        let yaml = format!(
            "dataset: {dataset}\nsource: {dataset}\n{from}key: [id]\nfields:\n  id: {{ column: ID, type: text }}\n"
        );
        DatasetMapping {
            dataset: dataset.into(),
            yaml,
        }
    }

    #[test]
    fn the_datasets_that_read_a_table() {
        let mappings = [
            mapping("credits", "from: { source: core, table: dbo.clients }\n"),
            mapping("savings", "from: { source: core, table: CLIENTS }\n"),
            mapping("loans", "from: { source: core, table: dbo.loans }\n"),
            mapping("other", "from: { source: branch, table: dbo.clients }\n"),
            mapping("unread", ""),
        ];
        assert_eq!(
            readers(&mappings, "core", "dbo.clients"),
            Some(vec!["credits".into(), "savings".into()])
        );
        assert_eq!(readers(&mappings, "core", "dbo.accounts"), Some(vec![]));
        let broken = [DatasetMapping {
            dataset: "x".into(),
            yaml: "not: [a mapping".into(),
        }];
        assert_eq!(readers(&broken, "core", "dbo.clients"), None);
    }

    /// Personal data allowed on the listed datasets only (as a policy on
    /// `pipeline/<d>` resources), so never on every dataset.
    struct On(&'static [&'static str]);
    impl contracts::Access for On {
        fn can(&self, action: &str, resource: &str) -> bool {
            action == PERSONAL
                && (resource.strip_prefix("pipeline/")).is_some_and(|d| self.0.contains(&d))
        }
        fn can_some(&self, action: &str) -> bool {
            action == PERSONAL && !self.0.is_empty()
        }
    }
    struct NoAudit;
    #[async_trait::async_trait]
    impl contracts::AuditTrail for NoAudit {
        async fn record(&self, _: &Caller, _: &contracts::AuditEntry) -> Result<(), String> {
            Ok(())
        }
    }
    fn caller(on: &'static [&'static str]) -> Caller {
        use std::sync::Arc;
        Caller::new(
            "a1".into(),
            None,
            "192.0.2.1".into(),
            None,
            Arc::new(On(on)),
            Arc::new(NoAudit),
        )
    }

    #[test]
    fn a_console_run_is_seen_with_the_permission_on_every_dataset_it_could_read() {
        let runs = |d: &[&str]| d.iter().map(|d| d.to_string()).collect::<Vec<_>>();
        let clients = caller(&["clientes_naturales", "clientes_juridicas"]);
        // Allowed on both datasets the run could read: seen, though not on
        // every dataset.
        assert!(!on_every_dataset(&clients));
        assert!(on_datasets(
            &clients,
            &runs(&["clientes_naturales", "clientes_juridicas"])
        ));
        assert!(on_datasets(&clients, &runs(&["clientes_naturales"])));
        // One the run could read without it: not seen.
        assert!(!on_datasets(
            &clients,
            &runs(&["clientes_naturales", "asesores"])
        ));
        // A run that names none falls back to every dataset.
        assert!(!on_datasets(&clients, &[]));
        // Without the permission at all: never.
        let none = caller(&[]);
        assert!(!on_datasets(&none, &runs(&["clientes_naturales"])));
    }
}

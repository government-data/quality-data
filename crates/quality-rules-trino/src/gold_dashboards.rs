//! `dataset_dashboards` (decision 0111, point 5): per dataset whether its
//! own dashboard «Quality · <Tabla>» is registered, and its title. One row
//! per dataset, no cut: a `dataset_dashboard` job replaces it.
//! bi-superset's reconciler reads `v_dataset_dashboards`; the view is
//! `SECURITY INVOKER`, so a person reads only the datasets they may.

use quality::layers_bucket::Catalogs;
use quality_rules_sql::quote_text;

use crate::gold::GOLD;
use crate::{Error, Statement};

/// The table.
pub const DATASET_DASHBOARDS: &str = "dataset_dashboards";

fn plain(sql: String) -> Statement {
    Statement { sql }
}

/// The table, made at the install with gold's.
pub(crate) fn install_table() -> Statement {
    plain(format!(
        "CREATE TABLE IF NOT EXISTS {GOLD}.\"{DATASET_DASHBOARDS}\" (dataset VARCHAR, \
         \"shown\" BOOLEAN, \"title\" VARCHAR, \"updated_at\" TIMESTAMP(6) WITH TIME ZONE)"
    ))
}

/// Its view, reading every bucket in `all` (decision 0114, layers per
/// bucket).
pub(crate) fn install_view(all: &[Catalogs]) -> Statement {
    let cols: Vec<String> = ["dataset", "\"shown\"", "\"title\"", "\"updated_at\""]
        .into_iter()
        .map(str::to_string)
        .collect();
    let view = plain(format!(
        "CREATE OR REPLACE VIEW {GOLD}.\"v_{DATASET_DASHBOARDS}\" SECURITY INVOKER AS \
         SELECT d.dataset, d.\"shown\", d.\"title\", d.\"updated_at\" \
         FROM \"gold\".\"quality_gold\".\"{DATASET_DASHBOARDS}\" d"
    ));
    crate::gold_views::with_buckets(view, &cols, all)
}

fn of_dataset(dataset: &str) -> Result<String, Error> {
    Ok(format!(
        "{GOLD}.\"{DATASET_DASHBOARDS}\" WHERE dataset = {}",
        quote_text(dataset)?
    ))
}

/// The dataset's row, counted before [`delete_dataset_dashboard`].
pub fn dataset_dashboard_rows(dataset: &str) -> Result<Statement, Error> {
    Ok(plain(format!(
        "SELECT count(*) FROM {}",
        of_dataset(dataset)?
    )))
}

/// The dataset's row removed.
pub fn delete_dataset_dashboard(dataset: &str) -> Result<Statement, Error> {
    Ok(plain(format!("DELETE FROM {}", of_dataset(dataset)?)))
}

/// The dataset's row written.
pub fn insert_dataset_dashboard(
    dataset: &str,
    shown: bool,
    title: &str,
) -> Result<Statement, Error> {
    Ok(plain(format!(
        "INSERT INTO {GOLD}.\"{DATASET_DASHBOARDS}\" (dataset, \"shown\", \"title\", \"updated_at\") \
         VALUES ({}, {shown}, {}, current_timestamp)",
        quote_text(dataset)?,
        quote_text(title)?
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_per_dataset_quoted() {
        let i = insert_dataset_dashboard("clientes", false, "Quality · O'Brien").unwrap();
        assert!(i
            .sql
            .contains("VALUES ('clientes', false, 'Quality · O''Brien', current_timestamp)"));
        assert!(delete_dataset_dashboard("x")
            .unwrap()
            .sql
            .ends_with("WHERE dataset = 'x'"));
        assert!(install_table()
            .sql
            .starts_with("CREATE TABLE IF NOT EXISTS"));
        assert!(install_view(&[]).sql.contains("SECURITY INVOKER"));
    }
}

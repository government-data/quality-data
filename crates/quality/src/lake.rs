//! The lake as the application sees it (decisions 0017, 0037 and 0078): its
//! warehouse, the grants the lake's adapter writes in its own policy
//! language ([`LakeGrant`]), and the warehouse's table catalog.

use async_trait::async_trait;

/// The lake's warehouse (bucket and table bucket): one installation is one
/// organisation, so it is one fixed name (decision 0101).
pub const WAREHOUSE: &str = "qd-lake";

pub use contracts::{LakeGrant, LakeRead, LakeTable};

/// Where a table's files are, as the warehouse's catalog says: never as a
/// worker says (decision 0037); and its namespace, made by the application.
#[async_trait]
pub trait TableCatalog: Send + Sync {
    /// Creates `namespace` unless it is there.
    async fn ensure_namespace(&self, warehouse: &str, namespace: &str) -> Result<(), String>;

    /// The tables of `namespace`, by name; none if it is not there.
    async fn tables(&self, warehouse: &str, namespace: &str) -> Result<Vec<String>, String>;

    /// The table's prefix in the warehouse bucket (`tables/<uuid>`), or
    /// `None` if there is no such table.
    async fn table_prefix(
        &self,
        warehouse: &str,
        namespace: &str,
        table: &str,
    ) -> Result<Option<String>, String>;

    /// Deletes the table with its files, and its namespace if it is left
    /// empty (decision 0055); `false` if there was no such table.
    async fn drop_table(
        &self,
        warehouse: &str,
        namespace: &str,
        table: &str,
    ) -> Result<bool, String>;

    /// Drops a layers bucket's `namespace` with its views, never a table
    /// (the lake refuses while it holds one): a retired bucket's gold,
    /// whose views keep the namespace once its tables are gone, so the core
    /// would not unmark it. `false` if there was no such namespace.
    async fn drop_namespace(&self, _warehouse: &str, _namespace: &str) -> Result<bool, String> {
        Err("this catalog drops no namespaces".into())
    }

    /// The warehouse's namespaces, by name (decision 0090, ruling 126).
    async fn namespaces(&self, _warehouse: &str) -> Result<Vec<String>, String> {
        Err("this catalog lists no namespaces".into())
    }

    /// A table's columns, name and type in order, from its metadata; `None`
    /// if there is no such table.
    async fn columns(
        &self,
        _warehouse: &str,
        _namespace: &str,
        _table: &str,
    ) -> Result<Option<Vec<(String, String)>>, String> {
        Err("this catalog reads no columns".into())
    }
}

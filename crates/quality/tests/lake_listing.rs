//! The lake listed by the server through its catalog port (decision 0090,
//! ruling 126): namespaces and tables in name order, each table's columns
//! from its metadata, a table dropped meanwhile left out, and a catalog
//! that fails fails the listing. Synthetic names only.

use std::collections::BTreeMap;

use quality::lake::TableCatalog;
use quality::lake_tables::list;

/// A table and its columns (`None`: dropped after it was listed).
type Table = (&'static str, Option<Vec<&'static str>>);

/// Namespaces to their tables.
struct Catalog(BTreeMap<&'static str, Vec<Table>>);

#[async_trait::async_trait]
impl TableCatalog for Catalog {
    async fn ensure_namespace(&self, _: &str, _: &str) -> Result<(), String> {
        unreachable!()
    }
    async fn tables(&self, _: &str, ns: &str) -> Result<Vec<String>, String> {
        let mut names: Vec<String> = self.0[ns].iter().map(|(t, _)| (*t).to_string()).collect();
        names.reverse();
        Ok(names)
    }
    async fn table_prefix(&self, _: &str, _: &str, _: &str) -> Result<Option<String>, String> {
        unreachable!()
    }
    async fn drop_table(&self, _: &str, _: &str, _: &str) -> Result<bool, String> {
        unreachable!()
    }
    async fn namespaces(&self, _: &str) -> Result<Vec<String>, String> {
        if self.0.contains_key("down") {
            return Err("the catalog did not answer".into());
        }
        Ok(self.0.keys().rev().map(|n| (*n).to_string()).collect())
    }
    async fn columns(
        &self,
        _: &str,
        ns: &str,
        table: &str,
    ) -> Result<Option<Vec<(String, String)>>, String> {
        let (_, columns) = self.0[ns].iter().find(|(t, _)| *t == table).unwrap();
        Ok(columns.as_ref().map(|c| {
            c.iter()
                .map(|n| ((*n).to_string(), "string".to_string()))
                .collect()
        }))
    }
}

#[tokio::test]
async fn the_lake_is_listed_in_name_order_with_each_tables_columns() {
    let catalog = Catalog(BTreeMap::from([
        ("loans_bronze", vec![("loans", Some(vec!["Id", "cut"]))]),
        (
            "cards_bronze",
            vec![("gone", None), ("cards", Some(vec!["Id"]))],
        ),
    ]));
    let listing = list(&catalog, &[]).await.unwrap();
    let named: Vec<String> = listing
        .tables
        .iter()
        .map(|t| {
            let columns: Vec<&str> = t.columns.iter().map(|c| c.name.as_str()).collect();
            format!("{}.{} ({})", t.schema, t.name, columns.join(", "))
        })
        .collect();
    assert_eq!(
        named,
        ["cards_bronze.cards (Id)", "loans_bronze.loans (Id, cut)"]
    );
    assert!(!listing.truncated);
    assert!(listing.is_valid());
}

#[tokio::test]
async fn a_catalog_that_does_not_answer_fails_the_listing() {
    let catalog = Catalog(BTreeMap::from([("down", Vec::new())]));
    assert!(list(&catalog, &[]).await.is_err());
}

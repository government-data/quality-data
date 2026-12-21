//! A files source's catalog (decision 0114, point 1): `src_<source>` `USING
//! hive`, its file metastore in the lake, the query engine's lake keys by
//! `${ENV:…}` (kept as references, never the keys); each part an external
//! Parquet table over its converted folder, and its rejects' table beside
//! it (`<part>__rejects`). Writes through the catalog are off: only the
//! converter writes those folders, once per file.

use quality_rules_sql::quote_text;

use crate::{quoted, Error, Statement};

/// The suffix of a part's rejects' table.
pub const REJECTS: &str = "__rejects";

/// The rejects' own columns, after the part's (text) columns and the
/// provenance: the column that failed and why.
pub const REJECT_COLUMNS: [&str; 2] = ["_column", "_reason"];

/// One part's tables.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilesPart<'a> {
    pub series: &'a str,
    pub part: &'a str,
    /// Its columns (Trino name, Trino type), provenance included.
    pub columns: &'a [(String, String)],
    /// `s3://<warehouse>/<prefix>/` of its converted Parquet.
    pub location: &'a str,
    /// `s3://<warehouse>/<prefix>/` of its rejects.
    pub rejects_location: &'a str,
}

fn plain(sql: String) -> Statement {
    Statement { sql }
}

/// The catalog, its metastore under `metastore` (`s3://…/_hive`).
pub fn create_files_catalog(source: &str, metastore: &str) -> Result<Statement, Error> {
    let props = [
        format!(
            "\"hive.metastore.catalog.dir\" = {}",
            quote_text(metastore)?
        ),
        "\"hive.metastore\" = 'file'".into(),
        "\"hive.non-managed-table-writes-enabled\" = 'false'".into(),
        "\"hive.recursive-directories\" = 'false'".into(),
        "\"fs.s3.enabled\" = 'true'".into(),
        "\"fs.cache.enabled\" = 'false'".into(),
        "\"s3.endpoint\" = '${ENV:TRINO_LAKE_S3_URL}'".into(),
        "\"s3.region\" = 'us-east-1'".into(),
        "\"s3.path-style-access\" = 'true'".into(),
        "\"s3.socket-connect-timeout\" = '5s'".into(),
        "\"s3.socket-timeout\" = '30s'".into(),
        "\"s3.max-error-retries\" = '3'".into(),
        "\"s3.aws-access-key\" = '${ENV:TRINO_LAKE_ACCESS_KEY}'".into(),
        "\"s3.aws-secret-key\" = '${ENV:TRINO_LAKE_SECRET_KEY}'".into(),
    ];
    Ok(plain(format!(
        "CREATE CATALOG {} USING hive WITH ({})",
        quoted(&format!("src_{source}"))?,
        props.join(", ")
    )))
}

/// A part's statements: its series' schema, then its table and its
/// rejects' table made again over their folders.
pub fn files_part(source: &str, p: &FilesPart<'_>) -> Result<Vec<Statement>, Error> {
    let catalog = quoted(&format!("src_{source}"))?;
    let schema = format!("{catalog}.{}", quoted(p.series)?);
    let table = |name: &str| -> Result<String, Error> { Ok(format!("{schema}.{}", quoted(name)?)) };
    let data = table(p.part)?;
    let rejects = table(&format!("{}{REJECTS}", p.part))?;
    let defs = |cols: &mut dyn Iterator<Item = (&str, &str)>| -> Result<String, Error> {
        let mut out = Vec::new();
        for (n, t) in cols {
            out.push(format!("{} {t}", quoted(n)?));
        }
        Ok(out.join(", "))
    };
    let provenance = |n: &str| n.starts_with('_');
    let data_defs = defs(&mut p.columns.iter().map(|(n, t)| (n.as_str(), t.as_str())))?;
    let mut text_cols: Vec<(&str, &str)> = p
        .columns
        .iter()
        .map(|(n, t)| {
            if provenance(n) {
                (n.as_str(), t.as_str())
            } else {
                (n.as_str(), "varchar")
            }
        })
        .collect();
    text_cols.extend(REJECT_COLUMNS.iter().map(|c| (*c, "varchar")));
    let reject_defs = defs(&mut text_cols.into_iter())?;
    let with = |loc: &str| -> Result<String, Error> {
        Ok(format!(
            "WITH (format = 'PARQUET', external_location = {})",
            quote_text(loc)?
        ))
    };
    Ok(vec![
        plain(format!("CREATE SCHEMA IF NOT EXISTS {schema}")),
        plain(format!("DROP TABLE IF EXISTS {data}")),
        plain(format!(
            "CREATE TABLE {data} ({data_defs}) {}",
            with(p.location)?
        )),
        plain(format!("DROP TABLE IF EXISTS {rejects}")),
        plain(format!(
            "CREATE TABLE {rejects} ({reject_defs}) {}",
            with(p.rejects_location)?
        )),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_catalog_keeps_key_references_and_no_writes() {
        let s = create_files_catalog("entregas", "s3://qd-lake/quality/landing/entregas/_hive")
            .unwrap()
            .sql;
        assert!(s.starts_with("CREATE CATALOG \"src_entregas\" USING hive WITH ("));
        assert!(s.contains("'${ENV:TRINO_LAKE_SECRET_KEY}'"));
        assert!(s.contains("\"hive.non-managed-table-writes-enabled\" = 'false'"));
        assert!(s.contains("'s3://qd-lake/quality/landing/entregas/_hive'"));
    }

    #[test]
    fn a_part_is_a_parquet_table_and_its_rejects_text() {
        let cols = vec![
            ("id".to_string(), "bigint".to_string()),
            ("valor".to_string(), "decimal(18,2)".to_string()),
            ("_file".to_string(), "varchar".to_string()),
            ("_line".to_string(), "bigint".to_string()),
        ];
        let p = FilesPart {
            series: "movs",
            part: "movs",
            columns: &cols,
            location: "s3://qd-lake/quality/landing/e/d/conv/movs/movs/",
            rejects_location: "s3://qd-lake/quality/landing/e/d/rejects/movs/movs/",
        };
        let sql: Vec<String> = files_part("e", &p)
            .unwrap()
            .into_iter()
            .map(|s| s.sql)
            .collect();
        assert_eq!(sql[0], "CREATE SCHEMA IF NOT EXISTS \"src_e\".\"movs\"");
        assert_eq!(
            sql[2],
            "CREATE TABLE \"src_e\".\"movs\".\"movs\" (\"id\" bigint, \"valor\" decimal(18,2), \
             \"_file\" varchar, \"_line\" bigint) WITH (format = 'PARQUET', \
             external_location = 's3://qd-lake/quality/landing/e/d/conv/movs/movs/')"
        );
        assert!(sql[4].starts_with(
            "CREATE TABLE \"src_e\".\"movs\".\"movs__rejects\" (\"id\" varchar, \"valor\" varchar, \
             \"_file\" varchar, \"_line\" bigint, \"_column\" varchar, \"_reason\" varchar)"
        ));
    }
}

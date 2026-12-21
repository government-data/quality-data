//! A files source's catalog (decision 0114, point 1): `src_<source>` `USING
//! hive`, its file metastore in the lake, the query engine's lake keys by
//! `${ENV:…}` (kept as references, never the keys); each part an external
//! Parquet table over its converted folder, and its rejects' table beside
//! it (`<part>__rejects`). Writes through the catalog are off: only the
//! converter writes those folders, once per file.

use quality_rules_sql::{quote_text, Cut};

use crate::extract::bronze_type;
use crate::loads::LOAD;
use crate::read::TablePath;
use crate::{quoted, Error, Statement};

/// The provenance columns a file's rows carry (decision 0114, point 5),
/// with their bronze types.
pub const PROVENANCE_COLUMNS: [(&str, &str); 4] = [
    ("_file", "VARCHAR"),
    ("_sheet", "VARCHAR"),
    ("_line", "BIGINT"),
    ("_offset", "BIGINT"),
];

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

/// Only the rows of the cut's files: by the objects Trino read them from.
fn of_files(paths: &[String]) -> Result<String, Error> {
    if paths.is_empty() {
        return Ok("false".into());
    }
    let mut lits = Vec::with_capacity(paths.len());
    for p in paths {
        lits.push(quote_text(p)?);
    }
    Ok(format!("\"$path\" IN ({})", lits.join(", ")))
}

/// A files part's load (decision 0114, point 6): the rows of the cut's
/// converted files (`paths`, their objects' `s3://` paths) into bronze,
/// each column cast to bronze's type as an extract does, provenance
/// included.
pub fn extract_files(
    bronze: &TablePath,
    source: &TablePath,
    columns: &[(String, String)],
    (cut, load): (&Cut, &str),
    paths: &[String],
) -> Result<Statement, Error> {
    let mut names = Vec::new();
    let mut casts = Vec::new();
    for (n, ty) in columns {
        let q = quoted(n)?;
        casts.push(format!("CAST({q} AS {}) AS {q}", bronze_type(ty).0));
        names.push(q);
    }
    Ok(plain(format!(
        "INSERT INTO {} ({}, cut, {LOAD}) SELECT {}, {}, {} FROM {} WHERE {}",
        bronze.sql()?,
        names.join(", "),
        casts.join(", "),
        cut.literal(),
        quote_text(load)?,
        source.sql()?,
        of_files(paths)?
    )))
}

/// The dataset's rejects' table (decision 0114, point 8), beside bronze:
/// one text column per source column bronze has (named as in bronze, so
/// bronze's masks are its own), the provenance, the column and the reason;
/// by cut and load like bronze.
pub fn create_rejects(rejects: &TablePath, columns: &[&str]) -> Result<Statement, Error> {
    let mut defs = Vec::new();
    for c in columns {
        defs.push(format!("{} VARCHAR", quoted(c)?));
    }
    defs.push(
        "\"_file\" VARCHAR, \"_sheet\" VARCHAR, \"_line\" BIGINT, \"_offset\" BIGINT, \
         \"_column\" VARCHAR, \"_reason\" VARCHAR"
            .into(),
    );
    defs.push(format!("cut DATE, {LOAD} VARCHAR"));
    Ok(plain(format!(
        "CREATE TABLE IF NOT EXISTS {} ({}) WITH (partitioning = ARRAY['cut', '{LOAD}'])",
        rejects.sql()?,
        defs.join(", ")
    )))
}

/// The source columns a files mapping reads, as bronze names them (the
/// listing's names), in the mapping's order, each once.
pub fn mapped_columns(
    mapping: &quality::mapping::Mapping,
    source_columns: &[(String, String)],
) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for f in mapping.fields.values() {
        let c = &f.value.column;
        let listed = source_columns
            .iter()
            .find(|(n, _)| quality::mapping::same_name(c, n))
            .map(|(n, _)| n.clone());
        if let Some(n) = listed {
            if !out.contains(&n) {
                out.push(n);
            }
        }
    }
    out
}

/// What a files dataset's `prepare` adds (decision 0114, point 8): its
/// rejects' table and every mapped column on it; nothing for a dataset
/// whose source is not files (its listing has no provenance).
pub fn prepare_rejects(
    rejects: &TablePath,
    mapping: &quality::mapping::Mapping,
    source_columns: &[(String, String)],
) -> Result<Vec<Statement>, Error> {
    if !source_columns
        .iter()
        .any(|(n, _)| n == PROVENANCE_COLUMNS[0].0)
    {
        return Ok(Vec::new());
    }
    let cols = mapped_columns(mapping, source_columns);
    let refs: Vec<&str> = cols.iter().map(String::as_str).collect();
    let mut out = vec![create_rejects(rejects, &refs)?];
    for c in &refs {
        out.push(rejects_add_column(rejects, c)?);
    }
    Ok(out)
}

/// A column added to the rejects' table since it was made.
pub fn rejects_add_column(rejects: &TablePath, column: &str) -> Result<Statement, Error> {
    Ok(plain(format!(
        "ALTER TABLE {} ADD COLUMN IF NOT EXISTS {} VARCHAR",
        rejects.sql()?,
        quoted(column)?
    )))
}

/// The cut's files' rejects into the dataset's rejects: each mapped
/// source column's text, the provenance, the column and the reason.
pub fn insert_rejects(
    rejects: &TablePath,
    source_rejects: &TablePath,
    columns: &[&str],
    (cut, load): (&Cut, &str),
    paths: &[String],
) -> Result<Statement, Error> {
    let mut names = String::new();
    for c in columns {
        names.push_str(&quoted(c)?);
        names.push_str(", ");
    }
    let rest = "\"_file\", \"_sheet\", \"_line\", \"_offset\", \"_column\", \"_reason\"";
    Ok(plain(format!(
        "INSERT INTO {} ({names}{rest}, cut, {LOAD}) SELECT {names}{rest}, {}, {} FROM {} WHERE {}",
        rejects.sql()?,
        cut.literal(),
        quote_text(load)?,
        source_rejects.sql()?,
        of_files(paths)?
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(c: &str, n: &str, t: &str) -> TablePath {
        TablePath {
            catalog: c.into(),
            namespace: n.into(),
            table: t.into(),
        }
    }

    #[test]
    fn a_files_load_reads_only_the_cut_s_files() {
        let cut = Cut::parse("2026-12-20").unwrap();
        let cols = vec![
            ("valor".to_string(), "decimal(38,2)".to_string()),
            ("_line".to_string(), "bigint".to_string()),
        ];
        let paths = vec!["s3://qd-lake/quality/landing/e/d/conv/m/m/ab-1.parquet".to_string()];
        let sql = extract_files(
            &path("lake", "movs_bronze", "movs"),
            &path("src_e", "m", "m"),
            &cols,
            (&cut, "run-1"),
            &paths,
        )
        .unwrap()
        .sql;
        assert_eq!(
            sql,
            "INSERT INTO \"lake\".\"movs_bronze\".\"movs\" (\"valor\", \"_line\", cut, _load) \
             SELECT CAST(\"valor\" AS decimal(38,2)) AS \"valor\", CAST(\"_line\" AS bigint) AS \"_line\", \
             DATE '2026-12-20', 'run-1' FROM \"src_e\".\"m\".\"m\" WHERE \"$path\" IN \
             ('s3://qd-lake/quality/landing/e/d/conv/m/m/ab-1.parquet')"
        );
        let none = extract_files(
            &path("lake", "b", "t"),
            &path("src_e", "m", "m"),
            &cols,
            (&cut, "r"),
            &[],
        )
        .unwrap()
        .sql;
        assert!(none.ends_with("WHERE false"));
    }

    #[test]
    fn rejects_land_under_bronze_s_names() {
        let cut = Cut::parse("2026-12-20").unwrap();
        let t = path("lake", "movs_bronze", "movs_rejects");
        let create = create_rejects(&t, &["valor"]).unwrap().sql;
        assert!(create.contains("\"valor\" VARCHAR, \"_file\" VARCHAR"));
        let sql = insert_rejects(
            &t,
            &path("src_e", "m", "m__rejects"),
            &["valor"],
            (&cut, "r"),
            &["s3://x/r.parquet".to_string()],
        )
        .unwrap()
        .sql;
        assert!(sql.contains("SELECT \"valor\", \"_file\", \"_sheet\""));
        assert!(sql.ends_with("WHERE \"$path\" IN ('s3://x/r.parquet')"));
    }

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

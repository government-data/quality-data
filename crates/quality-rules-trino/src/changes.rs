//! A `cdc` load (decision 0109): the changes a source's own change log
//! recorded, read through its catalog's `system.query`, and its version
//! read before each extraction.
//!
//! - SQL Server **Change Tracking**: `CHANGETABLE(CHANGES t, from)` gives
//!   each key changed after `from`, up to `to` (`SYS_CHANGE_VERSION`); the
//!   version is `CHANGE_TRACKING_CURRENT_VERSION()`, the oldest kept
//!   `CHANGE_TRACKING_MIN_VALID_VERSION` of the table (`NULL`: not
//!   tracked). The key must be the table's primary key.
//! - PostgreSQL **logical decoding**: the dataset's slot
//!   (`qd_<dataset>`, plugin `test_decoding`, made by the source's
//!   administrator) is peeked, never consumed, for the transactions that
//!   committed between two WAL positions (bytes since `0/0`); the next cut's `fingerprint` job advances it to
//!   the last accepted load's position, freeing the WAL before it. The
//!   key is read from each change's text; an update of the key itself is
//!   read under its old key until a whole read.
//!
//! Either way each changed key is joined to the table for its current
//! row: a key with none was deleted ([`DELETED`]). Reading a change twice
//! gives the same row, so a whole read and the changes after its version
//! may overlap.

use quality_rules_sql::{quote_text, Cut};

use crate::extract::bronze_type;
use crate::loads::{DELETED, LOAD};
use crate::read::TablePath;
use crate::{quoted, Error, Statement};

/// The source's change log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeLog<'a> {
    /// SQL Server Change Tracking.
    ChangeTracking,
    /// PostgreSQL logical decoding through the `slot`.
    LogicalDecoding { slot: &'a str },
}

/// A source column as the source spells it and as Trino lists it, with
/// the type Trino lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceColumn {
    pub source: String,
    pub listed: String,
    pub ty: String,
}

/// The changes of `table` (`src_<key>`, its schema and table) after
/// `from` up to `to` (included), by `key` (source names, among
/// `columns`).
#[derive(Debug, Clone, Copy)]
pub struct Changes<'a> {
    pub table: &'a TablePath,
    pub log: ChangeLog<'a>,
    pub key: &'a [&'a str],
    pub columns: &'a [SourceColumn],
    pub from: i64,
    pub to: i64,
}

/// The columns of a source version's row, as Trino types them.
pub const SOURCE_VERSION_COLUMNS: [(&str, &str); 2] =
    [("current_version", "bigint"), ("min_valid", "bigint")];

/// A `cdc` dataset's PostgreSQL slot: `qd_` and its name, `[a-z0-9_]`.
pub fn slot_name(dataset: &str) -> Result<String, Error> {
    if dataset.is_empty()
        || !dataset
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    {
        return Err(Error::UnknownField(dataset.to_owned()));
    }
    Ok(format!("qd_{dataset}"))
}

/// A SQL Server identifier between brackets.
fn bracket(name: &str) -> String {
    format!("[{}]", name.replace(']', "]]"))
}

/// A PostgreSQL identifier between double quotes.
fn dquote(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// A WAL position in bytes as PostgreSQL writes it (`X/Y`).
fn lsn(bytes: i64) -> String {
    let b = u64::try_from(bytes).unwrap_or(0);
    format!("{:X}/{:X}", b >> 32, b & 0xFFFF_FFFF)
}

/// `inner`, a query the source runs, read through `catalog`'s
/// `system.query`.
fn pass_through(catalog: &str, inner: &str) -> Result<String, Error> {
    Ok(format!(
        "TABLE({}.\"system\".\"query\"(query => {}))",
        quoted(catalog)?,
        quote_text(inner)?
    ))
}

/// A column's name in `test_decoding`'s text: as PostgreSQL's
/// `quote_identifier` writes it.
fn decoded_name(name: &str) -> String {
    let plain = name
        .bytes()
        .next()
        .is_some_and(|b| b.is_ascii_lowercase() || b == b'_')
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    if plain {
        name.to_owned()
    } else {
        dquote(name)
    }
}

/// A POSIX regular expression matching `text` literally.
fn regex_literal(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        if "\\^$.|?*+()[]{}".contains(ch) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// The changed keys of the table and their current rows, as the source
/// runs it.
fn inner_changes(c: &Changes<'_>) -> Result<String, Error> {
    let Some(first_key) = c.key.first() else {
        return Err(Error::UnknownField("key".into()));
    };
    match c.log {
        ChangeLog::ChangeTracking => change_tracking(c, first_key),
        ChangeLog::LogicalDecoding { slot } => logical_decoding(c, first_key, slot),
    }
}

/// [`inner_changes`] through SQL Server Change Tracking.
fn change_tracking(c: &Changes<'_>, first_key: &str) -> Result<String, Error> {
    let is_key = |s: &str| c.key.iter().any(|k| k.eq_ignore_ascii_case(s));
    let table = format!(
        "{}.{}",
        bracket(&c.table.namespace),
        bracket(&c.table.table)
    );
    let mut select = Vec::new();
    for col in c.columns {
        let side = if is_key(&col.source) { "ct" } else { "t" };
        select.push(format!(
            "{side}.{} AS {}",
            bracket(&col.source),
            bracket(&col.listed)
        ));
    }
    select.push(format!(
        "CASE WHEN t.{} IS NULL THEN 1 ELSE 0 END AS {}",
        bracket(first_key),
        bracket(DELETED)
    ));
    let on = c
        .key
        .iter()
        .map(|k| format!("t.{k} = ct.{k}", k = bracket(k)))
        .collect::<Vec<_>>()
        .join(" AND ");
    Ok(format!(
        "SELECT {} FROM CHANGETABLE(CHANGES {table}, {}) AS ct \
         LEFT JOIN {table} AS t ON {on} WHERE ct.SYS_CHANGE_VERSION <= {}",
        select.join(", "),
        c.from,
        c.to
    ))
}

/// [`inner_changes`] through a PostgreSQL `test_decoding` slot.
fn logical_decoding(c: &Changes<'_>, first_key: &str, slot: &str) -> Result<String, Error> {
    let table = format!("{}.{}", dquote(&c.table.namespace), dquote(&c.table.table));
    // test_decoding's table name: `table schema.table: …`.
    let decoded_table = format!(
        "table {}.{}: ",
        decoded_name(&c.table.namespace),
        decoded_name(&c.table.table)
    );
    let mut keys = Vec::new();
    for (i, k) in c.key.iter().enumerate() {
        // ` k[type]:value`, the value quoted (`'` doubled) or bare.
        let pattern = format!(
            " {}\\[[^]]*\\]:('(?:[^']|'')*'|[^ ]*)",
            regex_literal(&decoded_name(k))
        );
        keys.push(format!(
            "(SELECT CASE WHEN v LIKE '''%' THEN replace(substr(v, 2, length(v) - 2), '''''', '''') \
             ELSE v END FROM (SELECT substring(p.data from '{}') AS v) x) AS k{i}",
            pattern.replace('\'', "''")
        ));
    }
    let mut select = Vec::new();
    for col in c.columns {
        let at = c
            .key
            .iter()
            .position(|k| k.eq_ignore_ascii_case(&col.source));
        let value = match at {
            Some(i) => format!("COALESCE(t.{}::text, ch.k{i})", dquote(&col.source)),
            None => format!("t.{}", dquote(&col.source)),
        };
        select.push(format!("{value} AS {}", dquote(&col.listed)));
    }
    select.push(format!(
        "CASE WHEN t.{} IS NULL THEN 1 ELSE 0 END AS {}",
        dquote(first_key),
        dquote(DELETED)
    ));
    let on = c
        .key
        .iter()
        .enumerate()
        .map(|(i, k)| format!("t.{}::text = ch.k{i}", dquote(k)))
        .collect::<Vec<_>>()
        .join(" AND ");
    // A change's own position may come before the one read when
    // its transaction began: each transaction is taken by its
    // commit's, after `from` up to `to`, so it falls in one load.
    let like = decoded_table
        .replace('\'', "''")
        .replace('%', "\\%")
        .replace('_', "\\_");
    Ok(format!(
        "WITH p AS MATERIALIZED (SELECT * FROM \
         pg_logical_slot_peek_changes('{}', '{to}'::pg_lsn, NULL)), \
         c AS (SELECT xid FROM p WHERE data LIKE 'COMMIT%' \
         AND lsn > '{}'::pg_lsn AND lsn <= '{to}'::pg_lsn) \
         SELECT {} FROM (SELECT DISTINCT {} FROM p \
         WHERE p.xid IN (SELECT xid FROM c) AND p.data LIKE '{like}%' \
         AND p.data NOT LIKE '{like}TRUNCATE%') ch LEFT JOIN {table} t ON {on}",
        slot.replace('\'', "''"),
        lsn(c.from),
        select.join(", "),
        keys.join(", "),
        to = lsn(c.to),
    ))
}

/// One `cdc` load of the changes into bronze: each column cast by the
/// type table, [`DELETED`] set for a key with no current row. One
/// `INSERT`.
pub fn extract_changes(
    bronze: &TablePath,
    changes: &Changes<'_>,
    (cut, load): (&Cut, &str),
) -> Result<Statement, Error> {
    let mut names = Vec::new();
    let mut casts = Vec::new();
    for col in changes.columns {
        let q = quoted(&col.listed)?;
        casts.push(format!("CAST({q} AS {}) AS {q}", bronze_type(&col.ty).0));
        names.push(q);
    }
    let deleted = quoted(DELETED)?;
    Ok(Statement {
        sql: format!(
            "INSERT INTO {}.{}.{} ({}, {deleted}, cut, {LOAD}) SELECT {}, \
             CAST({deleted} AS integer) = 1, {}, {} FROM {}",
            quoted(&bronze.catalog)?,
            quoted(&bronze.namespace)?,
            quoted(&bronze.table)?,
            names.join(", "),
            casts.join(", "),
            cut.literal(),
            quote_text(load)?,
            pass_through(&changes.table.catalog, &inner_changes(changes)?)?
        ),
    })
}

/// The source's current change version and the oldest it keeps changes
/// after, one row ([`SOURCE_VERSION_COLUMNS`]); `min_valid` `NULL` when
/// the table is not tracked (or the slot does not exist).
pub fn source_version(table: &TablePath, log: ChangeLog<'_>) -> Result<Statement, Error> {
    let inner = match log {
        ChangeLog::ChangeTracking => {
            let name = format!("{}.{}", bracket(&table.namespace), bracket(&table.table));
            format!(
                "SELECT CAST(CHANGE_TRACKING_CURRENT_VERSION() AS bigint) AS current_version, \
                 CAST(CHANGE_TRACKING_MIN_VALID_VERSION(OBJECT_ID('{}')) AS bigint) AS min_valid",
                name.replace('\'', "''")
            )
        }
        ChangeLog::LogicalDecoding { slot } => format!(
            "SELECT (pg_current_wal_lsn() - '0/0'::pg_lsn)::bigint AS current_version, \
             (SELECT (confirmed_flush_lsn - '0/0'::pg_lsn)::bigint FROM pg_replication_slots \
             WHERE slot_name = '{}' AND plugin = 'test_decoding') AS min_valid",
            slot.replace('\'', "''")
        ),
    };
    Ok(Statement {
        sql: format!(
            "SELECT CAST(current_version AS bigint) AS current_version, \
             CAST(min_valid AS bigint) AS min_valid FROM {}",
            pass_through(&table.catalog, &inner)?
        ),
    })
}

/// An `upsert` by version (decision 0109): the source column it reads by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Counter<'a> {
    /// SQL Server's `rowversion` (`source` spelling): its bound is
    /// `MIN_ACTIVE_ROWVERSION()`, below which every change is committed.
    RowVersion { source: &'a str },
    /// An increasing integer column (Trino's `listed` name): its bound is
    /// the largest value and one.
    Increasing { listed: &'a str },
}

/// The rows of `table` an `upsert` by version reads: its version from
/// `from`, included, to `to`, left out.
#[derive(Debug, Clone, Copy)]
pub struct Counted<'a> {
    pub table: &'a TablePath,
    pub counter: Counter<'a>,
    pub columns: &'a [SourceColumn],
    pub from: i64,
    pub to: i64,
}

/// A version counter's bound now, one row ([`SOURCE_VERSION_COLUMNS`],
/// `min_valid` 0: every version is kept).
pub fn counter_version(table: &TablePath, counter: Counter<'_>) -> Result<Statement, Error> {
    let sql = match counter {
        Counter::RowVersion { .. } => format!(
            "SELECT CAST(current_version AS bigint) AS current_version, \
             CAST(min_valid AS bigint) AS min_valid FROM {}",
            pass_through(
                &table.catalog,
                "SELECT CAST(MIN_ACTIVE_ROWVERSION() AS bigint) AS current_version, \
                 CAST(0 AS bigint) AS min_valid"
            )?
        ),
        Counter::Increasing { listed } => format!(
            "SELECT CAST(coalesce(max({}), 0) + 1 AS bigint) AS current_version, \
             CAST(0 AS bigint) AS min_valid FROM {}",
            quoted(listed)?,
            table.sql()?
        ),
    };
    Ok(Statement { sql })
}

/// One `upsert` load by version into bronze: the rows whose version is
/// from `from` to `to` (left out), each column cast by the type table.
/// One `INSERT`.
pub fn extract_counted(
    bronze: &TablePath,
    counted: &Counted<'_>,
    (cut, load): (&Cut, &str),
) -> Result<Statement, Error> {
    let mut names = Vec::new();
    let mut casts = Vec::new();
    for col in counted.columns {
        let q = quoted(&col.listed)?;
        casts.push(format!("CAST({q} AS {}) AS {q}", bronze_type(&col.ty).0));
        names.push(q);
    }
    let from = match counted.counter {
        Counter::RowVersion { source } => {
            let select = counted
                .columns
                .iter()
                .map(|c| format!("{} AS {}", bracket(&c.source), bracket(&c.listed)))
                .collect::<Vec<_>>()
                .join(", ");
            let v = bracket(source);
            pass_through(
                &counted.table.catalog,
                &format!(
                    "SELECT {select} FROM {}.{} WHERE {v} >= CAST(CAST({} AS bigint) AS binary(8)) \
                     AND {v} < CAST(CAST({} AS bigint) AS binary(8))",
                    bracket(&counted.table.namespace),
                    bracket(&counted.table.table),
                    counted.from,
                    counted.to
                ),
            )?
        }
        Counter::Increasing { listed } => {
            let v = quoted(listed)?;
            format!(
                "{} WHERE {v} >= {} AND {v} < {}",
                counted.table.sql()?,
                counted.from,
                counted.to
            )
        }
    };
    Ok(Statement {
        sql: format!(
            "INSERT INTO {}.{}.{} ({}, cut, {LOAD}) SELECT {}, {}, {} FROM {from}",
            quoted(&bronze.catalog)?,
            quoted(&bronze.namespace)?,
            quoted(&bronze.table)?,
            names.join(", "),
            casts.join(", "),
            cut.literal(),
            quote_text(load)?
        ),
    })
}

/// The PostgreSQL slot moved to `to` (never back, never past the WAL's
/// end), freeing the WAL before it: the last accepted load's position.
pub fn advance_slot(catalog: &str, slot: &str, to: i64) -> Result<Statement, Error> {
    let inner = format!(
        "SELECT CAST(end_lsn AS text) AS end_lsn FROM pg_replication_slot_advance('{}', '{}'::pg_lsn)",
        slot.replace('\'', "''"),
        lsn(to)
    );
    Ok(Statement {
        sql: format!(
            "SELECT CAST(end_lsn AS varchar) AS end_lsn FROM {}",
            pass_through(catalog, &inner)?
        ),
    })
}

/// [`crate::source_fingerprints`] on PostgreSQL: per day of `column`, the
/// rows and the sum of each row's SHA-256 of `columns` (the first 8 bytes
/// as a `bigint`, modulo a prime).
pub fn pg_fingerprints(
    table: &TablePath,
    column: &str,
    columns: &[&str],
    (first, until): (&Cut, &Cut),
) -> Result<Statement, Error> {
    let values = columns
        .iter()
        .map(|c| format!("COALESCE({}::text, '\u{2205}')", dquote(c)))
        .collect::<Vec<_>>()
        .join(", ");
    let c = dquote(column);
    let inner = format!(
        "SELECT {c}::date AS d, count(*) AS n, \
         sum(('x' || substr(encode(sha256(convert_to(concat_ws('|', {values}), 'UTF8')), 'hex'), 1, 16))::bit(64)::bigint \
         % 1000000007) AS h \
         FROM {}.{} WHERE {c} >= '{}' AND {c} < '{}' GROUP BY 1",
        dquote(&table.namespace),
        dquote(&table.table),
        first.as_str(),
        until.as_str(),
    );
    Ok(Statement {
        sql: format!(
            "SELECT CAST(d AS date) AS day, CAST(n AS bigint) AS row_count, \
             CAST(h AS bigint) AS fingerprint FROM {}",
            pass_through(&table.catalog, &inner)?
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(table: &str) -> TablePath {
        TablePath {
            catalog: "src_dev__db".into(),
            namespace: "dbo".into(),
            table: table.into(),
        }
    }

    fn cols() -> Vec<SourceColumn> {
        [("Id", "id", "bigint"), ("Valor", "valor", "decimal(18,2)")]
            .iter()
            .map(|(s, l, ty)| SourceColumn {
                source: (*s).into(),
                listed: (*l).into(),
                ty: (*ty).into(),
            })
            .collect()
    }

    #[test]
    fn change_tracking_joins_each_changed_key_to_its_current_row() {
        let table = t("Tx");
        let cols = cols();
        let c = Changes {
            table: &table,
            log: ChangeLog::ChangeTracking,
            key: &["Id"],
            columns: &cols,
            from: 5,
            to: 9,
        };
        let cut = Cut::parse("2026-12-07").unwrap();
        let s = extract_changes(&t("tx"), &c, (&cut, "job-1")).unwrap().sql;
        assert!(s.starts_with(
            "INSERT INTO \"src_dev__db\".\"dbo\".\"tx\" (\"id\", \"valor\", \"_deleted\", cut, _load) \
             SELECT CAST(\"id\" AS bigint) AS \"id\", CAST(\"valor\" AS decimal(18,2)) AS \"valor\", \
             CAST(\"_deleted\" AS integer) = 1, DATE '2026-12-07', 'job-1' \
             FROM TABLE(\"src_dev__db\".\"system\".\"query\"(query => 'SELECT ct.[Id] AS [id], t.[Valor] AS [valor], \
             CASE WHEN t.[Id] IS NULL THEN 1 ELSE 0 END AS [_deleted] \
             FROM CHANGETABLE(CHANGES [dbo].[Tx], 5) AS ct LEFT JOIN [dbo].[Tx] AS t ON t.[Id] = ct.[Id] \
             WHERE ct.SYS_CHANGE_VERSION <= 9'))"
        ), "{s}");
        let v = source_version(&table, ChangeLog::ChangeTracking)
            .unwrap()
            .sql;
        assert!(
            v.contains("CHANGE_TRACKING_MIN_VALID_VERSION(OBJECT_ID(''[dbo].[Tx]''))"),
            "{v}"
        );
    }

    #[test]
    fn an_upsert_by_version_reads_between_two_versions() {
        let table = t("Tx");
        let cols = cols();
        let cut = Cut::parse("2026-12-07").unwrap();
        let rv = Counted {
            table: &table,
            counter: Counter::RowVersion { source: "RV" },
            columns: &cols,
            from: 700,
            to: 900,
        };
        let s = extract_counted(&t("tx"), &rv, (&cut, "job-1")).unwrap().sql;
        assert!(
            s.starts_with(
                "INSERT INTO \"src_dev__db\".\"dbo\".\"tx\" (\"id\", \"valor\", cut, _load) \
             SELECT CAST(\"id\" AS bigint) AS \"id\""
            ),
            "{s}"
        );
        assert!(s.ends_with(
            "query => 'SELECT [Id] AS [id], [Valor] AS [valor] FROM [dbo].[Tx] \
             WHERE [RV] >= CAST(CAST(700 AS bigint) AS binary(8)) AND [RV] < CAST(CAST(900 AS bigint) AS binary(8))'))"
        ), "{s}");
        let n = Counted {
            counter: Counter::Increasing { listed: "seq" },
            ..rv
        };
        let s = extract_counted(&t("tx"), &n, (&cut, "job-1")).unwrap().sql;
        assert!(
            s.ends_with(
                "FROM \"src_dev__db\".\"dbo\".\"Tx\" WHERE \"seq\" >= 700 AND \"seq\" < 900"
            ),
            "{s}"
        );
        let v = counter_version(&table, Counter::RowVersion { source: "RV" })
            .unwrap()
            .sql;
        assert!(v.contains("MIN_ACTIVE_ROWVERSION()"), "{v}");
        let v = counter_version(&table, Counter::Increasing { listed: "seq" })
            .unwrap()
            .sql;
        assert!(
            v.starts_with("SELECT CAST(coalesce(max(\"seq\"), 0) + 1 AS bigint)"),
            "{v}"
        );
    }

    #[test]
    fn logical_decoding_peeks_the_slot_between_two_positions() {
        let table = TablePath {
            namespace: "public".into(),
            ..t("tx")
        };
        let cols = cols();
        let c = Changes {
            table: &table,
            log: ChangeLog::LogicalDecoding { slot: "qd_tx" },
            key: &["Id"],
            columns: &cols,
            from: 0x1_0000_0010,
            to: 0x1_0000_0FF0,
        };
        let cut = Cut::parse("2026-12-07").unwrap();
        let s = extract_changes(&t("tx"), &c, (&cut, "job-1")).unwrap().sql;
        for part in [
            "pg_logical_slot_peek_changes(''qd_tx'', ''1/FF0''::pg_lsn, NULL))",
            "AND lsn > ''1/10''::pg_lsn AND lsn <= ''1/FF0''::pg_lsn",
            "p.data LIKE ''table public.tx: %''",
        ] {
            assert!(s.contains(part), "{part}: {s}");
        }
        assert!(
            s.contains("COALESCE(t.\"Id\"::text, ch.k0) AS \"id\", t.\"Valor\" AS \"valor\""),
            "{s}"
        );
        assert!(
            s.contains("substring(p.data from '' \"Id\"\\[[^]]*\\]:"),
            "{s}"
        );
        assert!(
            s.contains("LEFT JOIN \"public\".\"tx\" t ON t.\"Id\"::text = ch.k0"),
            "{s}"
        );
        assert_eq!(
            slot_name("detallado_operaciones").unwrap(),
            "qd_detallado_operaciones"
        );
        assert!(slot_name("x'y").is_err());
        let a = advance_slot("src_pg", "qd_tx", 0x16_B374_D848).unwrap().sql;
        assert!(
            a.contains("pg_replication_slot_advance(''qd_tx'', ''16/B374D848''::pg_lsn)"),
            "{a}"
        );
    }
}

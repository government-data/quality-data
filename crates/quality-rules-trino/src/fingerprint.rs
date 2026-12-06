//! A source's fingerprint per day (decision 0109, `corrections:
//! fingerprint`): computed by the source's own engine through its
//! catalog's `system.query`, so one row per day travels, and compared by
//! the core with the same engine's fingerprint of the last accepted load,
//! never with the lake's (another engine, other types). SQL Server only.

use quality_rules_sql::{quote_text, Cut};

use crate::read::TablePath;
use crate::{quoted, Error, Statement};

/// The columns of a fingerprint's rows, as Trino types them.
pub const FINGERPRINT_COLUMNS: [(&str, &str); 3] = [
    ("day", "date"),
    ("row_count", "bigint"),
    ("fingerprint", "bigint"),
];

/// A SQL Server identifier between brackets.
fn bracket(name: &str) -> String {
    format!("[{}]", name.replace(']', "]]"))
}

/// One row per day of `[first, until)` of `table` (`src_<key>`, its schema
/// and table) by its date or timestamp `column`: the day, its rows and the
/// sum of each row's SHA-256 of `columns` (their first 8 bytes as a
/// `bigint`, modulo a prime so the sum never overflows). A day with no row
/// has no row.
pub fn source_fingerprints(
    table: &TablePath,
    column: &str,
    columns: &[&str],
    (first, until): (&Cut, &Cut),
) -> Result<Statement, Error> {
    let values = columns
        .iter()
        .map(|c| {
            format!(
                "COALESCE(CAST({} AS nvarchar(4000)), N'\u{2205}')",
                bracket(c)
            )
        })
        .collect::<Vec<_>>()
        .join(", ");
    let day = format!("CAST({} AS date)", bracket(column));
    let date = |c: &Cut| format!("'{}'", c.as_str());
    let inner = format!(
        "SELECT {day} AS d, COUNT_BIG(*) AS n, \
         SUM(CAST(CAST(HASHBYTES('SHA2_256', CONCAT_WS('|', {values})) AS binary(8)) AS bigint) \
         % 1000000007) AS h \
         FROM {}.{} WHERE {c} >= {} AND {c} < {} GROUP BY {day}",
        bracket(&table.namespace),
        bracket(&table.table),
        date(first),
        date(until),
        c = bracket(column),
    );
    Ok(Statement {
        sql: format!(
            "SELECT CAST(d AS date) AS day, CAST(n AS bigint) AS row_count, \
             CAST(h AS bigint) AS fingerprint \
             FROM TABLE({}.\"system\".\"query\"(query => {}))",
            quoted(&table.catalog)?,
            quote_text(&inner)?
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fingerprint_is_the_sources_own_per_day() {
        let t = TablePath {
            catalog: "src_sqlserver".into(),
            namespace: "dbo".into(),
            table: "Detallado]Ops".into(),
        };
        let c = |s: &str| Cut::parse(s).unwrap();
        let s = source_fingerprints(
            &t,
            "FechaProceso",
            &["Id", "Nit"],
            (&c("2025-12-07"), &c("2026-12-04")),
        )
        .unwrap()
        .sql;
        assert!(s.starts_with(
            "SELECT CAST(d AS date) AS day, CAST(n AS bigint) AS row_count, \
             CAST(h AS bigint) AS fingerprint FROM TABLE(\"src_sqlserver\".\"system\".\"query\"(query => 'SELECT CAST([FechaProceso] AS date) AS d"
        ), "{s}");
        assert!(s.contains("FROM [dbo].[Detallado]]Ops] WHERE [FechaProceso] >= ''2025-12-07'' AND [FechaProceso] < ''2026-12-04''"), "{s}");
        assert!(s.contains("CONCAT_WS(''|'', COALESCE(CAST([Id] AS nvarchar(4000)), N''\u{2205}''), COALESCE(CAST([Nit]"), "{s}");
        assert!(
            s.ends_with("GROUP BY CAST([FechaProceso] AS date)'))"),
            "{s}"
        );
    }
}

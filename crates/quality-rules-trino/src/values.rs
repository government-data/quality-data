//! Values reads (decision 0090, point 7.4 and rulings 79 to 81): the only
//! statements whose rows carry values, each with a hard `LIMIT`. Their rows
//! go to the core on the values route, never into gold or a report.

use quality_rules_sql::quote_text;

use std::collections::BTreeMap;

use quality::layers_bucket::Catalogs;

use crate::{quoted, Error, Statement, TablePath};

/// A map's aggregates per column: empty, distinct, shortest and longest,
/// then one per pattern (decision 0038).
pub const PROFILE_PER_COLUMN: [&str; 4] = ["empty", "distinct", "min_length", "max_length"];

/// The name of a map profile's aggregate `what` of the `i`-th column.
pub fn profile_column(i: usize, what: &str) -> String {
    format!("c{i}_{what}")
}

/// How many bytes of a binary value a page shows, as hexadecimal.
const BINARY_SHOWN: u32 = 16;

/// A binary column (`varbinary`) as a page shows it: Trino casts no bytes
/// to text, so `0x` and the hexadecimal of its first [`BINARY_SHOWN`]
/// bytes, then `… (N bytes)` when it is longer; `NULL` kept.
fn binary_text(c: &str) -> String {
    format!(
        "CASE WHEN length({c}) <= {BINARY_SHOWN} THEN concat('0x', to_hex({c})) \
         ELSE concat('0x', to_hex(substr({c}, 1, {BINARY_SHOWN})), '… (', \
         CAST(length({c}) AS varchar), ' bytes)') END"
    )
}

/// A page of a source table's records as text, `limit` rows from `offset`,
/// in `order` (descending if asked) when one is given: each column cast to
/// `varchar` under its own name, `NULL` kept; a column of `binary` (bytes:
/// a `rowversion`, a `geography`) shown as hexadecimal.
pub fn source_page(
    table: &TablePath,
    columns: &[String],
    binary: &[String],
    order: Option<(&str, bool)>,
    offset: u64,
    limit: u64,
) -> Result<Statement, Error> {
    let mut select = Vec::with_capacity(columns.len());
    for name in columns {
        let c = quoted(name)?;
        if binary.contains(name) {
            select.push(format!("{} AS {c}", binary_text(&c)));
        } else {
            select.push(format!("CAST({c} AS varchar) AS {c}"));
        }
    }
    let order = match order {
        Some((column, descending)) => format!(
            " ORDER BY {}{}",
            quoted(column)?,
            if descending { " DESC" } else { "" }
        ),
        None => String::new(),
    };
    Ok(Statement {
        sql: format!(
            "SELECT {} FROM {}{order} OFFSET {offset} LIMIT {limit}",
            select.join(", "),
            table.sql()?
        ),
    })
}

/// A map's profile of a source table (decision 0038; decision 0090, ruling
/// 79): over its first `sample` rows, one row of counts: `sampled`, then for
/// each column, in order, [`PROFILE_PER_COLUMN`] and how many values fully
/// match each of `patterns` (named `pattern_<i>`), then, with `keys` (the
/// owners' directory keys, decision 0112), how many values are one of them
/// (`owner_keys`; the keys written once, in a one-row `k`). Empty as
/// decision 0033 says: `NULL`, or only spaces including U+00A0. Counts only.
pub fn source_profile(
    table: &TablePath,
    columns: &[String],
    sample: u64,
    patterns: &[&str],
    keys: &[String],
) -> Result<Statement, Error> {
    let mut parts = vec!["count(*) AS \"sampled\"".to_owned()];
    for (i, column) in columns.iter().enumerate() {
        let c = quoted(column)?;
        let v = format!("CAST({c} AS varchar)");
        let empty = format!("({v} IS NULL OR regexp_like({v}, '^[\\s\\x{{00A0}}]*$'))");
        let name = |what: &str| quoted(&profile_column(i, what));
        parts.push(format!(
            "count(*) FILTER (WHERE {empty}) AS {}",
            name("empty")?
        ));
        // Distinct values through a histogram, one plain aggregation: a
        // `count(DISTINCT …)` per column is a mark-distinct step each, and a
        // wide table's profile (65 columns of a fixed-width file) ran past
        // Trino's 5 minutes where this answers in seconds; same count, the
        // empty values left out by the filter.
        parts.push(format!(
            "coalesce(cardinality(histogram({v}) FILTER (WHERE NOT {empty})), 0) AS {}",
            name("distinct")?
        ));
        parts.push(format!(
            "min(length({v})) FILTER (WHERE NOT {empty}) AS {}",
            name("min_length")?
        ));
        parts.push(format!(
            "max(length({v})) FILTER (WHERE NOT {empty}) AS {}",
            name("max_length")?
        ));
        for (p, pattern) in patterns.iter().enumerate() {
            parts.push(format!(
                "count(*) FILTER (WHERE regexp_like({v}, {})) AS {}",
                quote_text(&format!("^(?:{pattern})$"))?,
                name(&format!("pattern_{p}"))?
            ));
        }
        if !keys.is_empty() {
            parts.push(format!(
                "count(*) FILTER (WHERE contains(k.keys, {v})) AS {}",
                name("owner_keys")?
            ));
        }
    }
    let (with_keys, from) = if keys.is_empty() {
        (String::new(), "s")
    } else {
        let list = keys
            .iter()
            .map(|k| quote_text(k))
            .collect::<Result<Vec<_>, _>>()?;
        (
            format!(", k AS (SELECT ARRAY[{}] AS keys)", list.join(", ")),
            "s CROSS JOIN k",
        )
    };
    Ok(Statement {
        sql: format!(
            "WITH s AS (SELECT * FROM {} LIMIT {sample}){with_keys} SELECT {} FROM {from}",
            table.sql()?,
            parts.join(", ")
        ),
    })
}

/// The lookup of one entity (decision 0090, rulings 81 and 102): the
/// document in `{{document}}` normalized as a document key is (digits
/// only, no leading zeros) and hashed in Trino with the findings key, then
/// its ICD and band in the latest current run of each of `datasets` whose
/// entity is that hash. One row per dataset: no hash, no other entity.
///
/// Each dataset's `entity_icd` is read from its own bucket's catalog
/// (`buckets`: the bucketed datasets' catalogs by name; one not named is
/// in `qd-lake`, written against the neutral `lake` the compiler moves
/// there): a table is per bucket, while `current_run` is a view every
/// bucket's catalog unions (decision 0114, layers per bucket).
pub fn entity_lookup(
    datasets: &[String],
    buckets: &BTreeMap<String, Catalogs>,
) -> Result<Statement, Error> {
    let gold = "\"lake\".\"quality_gold\"";
    if datasets.is_empty() {
        return Err(Error::UnknownField("datasets".into()));
    }
    // Each catalog's datasets, in the order first met.
    let mut by_catalog: Vec<(String, Vec<String>)> = Vec::new();
    for d in datasets {
        let catalog = buckets
            .get(d)
            .filter(|c| !c.is_platform())
            .map_or_else(|| "lake".to_owned(), |c| c.lake.clone());
        let name = quote_text(d)?;
        match by_catalog.iter_mut().find(|(c, _)| *c == catalog) {
            Some((_, names)) => names.push(name),
            None => by_catalog.push((catalog, vec![name])),
        }
    }
    let names = by_catalog
        .iter()
        .flat_map(|(_, n)| n.iter().cloned())
        .collect::<Vec<_>>()
        .join(", ");
    let icd = by_catalog
        .iter()
        .map(|(catalog, names)| {
            Ok(format!(
                "SELECT dataset, cut, run_id, entity, icd, band \
                 FROM {}.\"quality_gold\".\"entity_icd\" WHERE dataset IN ({})",
                quoted(catalog)?,
                names.join(", ")
            ))
        })
        .collect::<Result<Vec<_>, Error>>()?
        .join(" UNION ALL ");
    Ok(Statement {
        sql: format!(
            "WITH h AS (SELECT \"key\" FROM {key}), \
             d AS (SELECT lower(to_hex(hmac_sha256(to_utf8(\
             NULLIF(trim(LEADING '0' FROM regexp_replace({{{{document}}}}, '[^0-9]', '')), '')), \
             h.\"key\"))) AS k FROM h), \
             e AS ({icd}), \
             l AS (SELECT dataset, max(cut) AS cut FROM {gold}.\"current_run\" \
             WHERE dataset IN ({names}) GROUP BY dataset) \
             SELECT e.dataset, CAST(e.cut AS varchar) AS cut, e.icd, e.band \
             FROM e \
             JOIN {gold}.\"current_run\" r \
             ON e.dataset = r.dataset AND e.cut = r.cut AND e.run_id = r.run_id \
             JOIN l ON l.dataset = e.dataset AND l.cut = e.cut \
             JOIN d ON e.entity = d.k",
            key = crate::FINDINGS_KEY,
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> TablePath {
        TablePath {
            catalog: "src_core".into(),
            namespace: "public".into(),
            table: "loans".into(),
        }
    }

    #[test]
    fn a_page_reads_every_column_as_text_with_a_hard_limit() {
        let cols = ["loan_id".to_string(), "Amount".to_string()];
        let s = source_page(&table(), &cols, &[], Some(("loan_id", true)), 2000, 1001).unwrap();
        assert_eq!(
            s.sql,
            "SELECT CAST(\"loan_id\" AS varchar) AS \"loan_id\", CAST(\"Amount\" AS varchar) AS \"Amount\" \
             FROM \"src_core\".\"public\".\"loans\" ORDER BY \"loan_id\" DESC OFFSET 2000 LIMIT 1001"
        );
        let plain = source_page(&table(), &cols[..1], &[], None, 0, 1001).unwrap();
        assert!(plain.sql.ends_with("\"loans\" OFFSET 0 LIMIT 1001"));
        let odd = source_page(&table(), &["a\"b".into()], &[], None, 0, 1).unwrap();
        assert!(odd
            .sql
            .starts_with("SELECT CAST(\"a\"\"b\" AS varchar) AS \"a\"\"b\" FROM"));
        assert!(source_page(&table(), &["a\u{0}".into()], &[], None, 0, 1).is_err());
    }

    #[test]
    fn a_binary_column_is_shown_as_hexadecimal_not_cast_to_text() {
        let cols = ["id".to_string(), "rv".to_string()];
        let s = source_page(&table(), &cols, &cols[1..], None, 0, 11).unwrap();
        assert!(s
            .sql
            .starts_with("SELECT CAST(\"id\" AS varchar) AS \"id\", CASE "));
        assert!(!s.sql.contains("CAST(\"rv\" AS varchar)"));
        assert!(s.sql.contains(
            "CASE WHEN length(\"rv\") <= 16 THEN concat('0x', to_hex(\"rv\")) \
             ELSE concat('0x', to_hex(substr(\"rv\", 1, 16)), '… (', \
             CAST(length(\"rv\") AS varchar), ' bytes)') END AS \"rv\" FROM"
        ));
    }

    #[test]
    fn a_profile_counts_each_column_of_a_sample() {
        let cols = ["email".to_string()];
        let s = source_profile(&table(), &cols, 40, &[r"\d{5,12}"], &[]).unwrap();
        assert!(s.sql.starts_with(
            "WITH s AS (SELECT * FROM \"src_core\".\"public\".\"loans\" LIMIT 40) SELECT count(*) AS \"sampled\", "
        ));
        assert!(s.sql.contains(
            "count(*) FILTER (WHERE (CAST(\"email\" AS varchar) IS NULL OR regexp_like(CAST(\"email\" AS varchar), '^[\\s\\x{00A0}]*$'))) AS \"c0_empty\""
        ));
        assert!(s.sql.contains(
            "count(*) FILTER (WHERE regexp_like(CAST(\"email\" AS varchar), '^(?:\\d{5,12})$')) AS \"c0_pattern_0\""
        ));
        assert!(s.sql.contains("AS \"c0_max_length\", count(*)"));
        assert!(s.sql.contains(
            "coalesce(cardinality(histogram(CAST(\"email\" AS varchar)) FILTER (WHERE NOT (CAST(\"email\" AS varchar) IS NULL OR regexp_like(CAST(\"email\" AS varchar), '^[\\s\\x{00A0}]*$')))), 0) AS \"c0_distinct\""
        ));
        assert!(!s.sql.contains("DISTINCT"));
        assert!(s.sql.ends_with("AS \"c0_pattern_0\" FROM s"));
        assert!(source_profile(&table(), &cols, 1, &["a'b"], &[])
            .unwrap()
            .sql
            .contains("'^(?:a''b)$'"));
    }

    #[test]
    fn a_profile_counts_the_owners_keys_written_once() {
        let cols = ["code".to_string(), "name".to_string()];
        let keys = ["990001".to_string(), "99'2".to_string()];
        let s = source_profile(&table(), &cols, 40, &[], &keys).unwrap();
        assert!(s
            .sql
            .contains("LIMIT 40), k AS (SELECT ARRAY['990001', '99''2'] AS keys) SELECT"));
        assert!(s.sql.contains(
            "count(*) FILTER (WHERE contains(k.keys, CAST(\"code\" AS varchar))) AS \"c0_owner_keys\""
        ));
        assert!(s.sql.contains("AS \"c1_owner_keys\" FROM s CROSS JOIN k"));
        assert_eq!(s.sql.matches("990001").count(), 1);
    }

    #[test]
    fn a_lookup_hashes_the_document_in_the_engine_and_reads_its_datasets_only() {
        let s = entity_lookup(&["loans".into(), "cards".into()], &BTreeMap::new()).unwrap();
        assert!(s.sql.contains("regexp_replace({{document}}, '[^0-9]', '')"));
        assert!(s
            .sql
            .contains("FROM \"lake\".\"quality_secrets\".\"findings_key\""));
        assert!(s.sql.contains("WHERE dataset IN ('loans', 'cards')"));
        assert!(s.sql.ends_with("JOIN d ON e.entity = d.k"));
        assert!(entity_lookup(&[], &BTreeMap::new()).is_err());
    }

    #[test]
    fn a_lookup_reads_each_dataset_s_entities_from_its_bucket() {
        let buckets: BTreeMap<String, Catalogs> = [
            (
                "clientes".to_string(),
                Catalogs::of(Some("datos-b")).unwrap(),
            ),
            (
                "asesores".to_string(),
                Catalogs::of(Some("datos-a")).unwrap(),
            ),
            ("otros".to_string(), Catalogs::platform()),
        ]
        .into_iter()
        .collect();
        let datasets = ["clientes", "loans", "asesores", "otros", "cards"].map(String::from);
        let s = entity_lookup(&datasets, &buckets).unwrap().sql;
        assert!(s.contains(
            "FROM \"lake_datos_b\".\"quality_gold\".\"entity_icd\" WHERE dataset IN ('clientes')"
        ));
        assert!(s.contains(
            "FROM \"lake_datos_a\".\"quality_gold\".\"entity_icd\" WHERE dataset IN ('asesores')"
        ));
        // `qd-lake`'s, named or not, through the neutral catalog.
        assert!(s.contains(
            "FROM \"lake\".\"quality_gold\".\"entity_icd\" WHERE dataset IN ('loans', 'otros', 'cards')"
        ));
        assert_eq!(s.matches("UNION ALL").count(), 2);
        assert!(s.contains(
            "WHERE dataset IN ('clientes', 'loans', 'otros', 'cards', 'asesores') GROUP BY"
        ));
    }
}

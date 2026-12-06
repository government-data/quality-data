//! Extraction through Trino (decision 0090, point 9, step 13).

mod trino;

use quality_rules_trino::{
    bronze_type, create_bronze, create_catalog, drop_catalog, extract, split, Connector,
    Conversion, Cut, Source, SourceWindow, TablePath,
};

fn t(catalog: &str, ns: &str, table: &str) -> TablePath {
    TablePath {
        catalog: catalog.into(),
        namespace: ns.into(),
        table: table.into(),
    }
}

#[test]
fn the_type_table_says_what_bronze_keeps() {
    use Conversion::*;
    let cases = [
        ("timestamp(7)", "timestamp(6)", TruncatedPrecision),
        ("timestamp(3)", "timestamp(6)", Exact),
        (
            "timestamp(7) with time zone",
            "timestamp(6) with time zone",
            OffsetDropped,
        ),
        ("time(7)", "time(6)", TruncatedPrecision),
        ("tinyint", "smallint", Exact),
        ("number", "varchar", Text),
        ("char(5)", "char(5)", Exact),
        ("decimal(38,10)", "decimal(38,10)", Exact),
    ];
    for (from, to, c) in cases {
        assert_eq!(bronze_type(from), (to.to_string(), c), "{from}");
    }
}

#[test]
fn a_source_catalog_holds_no_secret() {
    let s = create_catalog("core1", Connector::Oracle, "jdbc:oracle:thin:@db:1521/ORCL")
        .unwrap()
        .sql;
    assert!(s.starts_with("CREATE CATALOG \"src_core1\" USING oracle WITH ("));
    assert!(s.contains("\"password-credential-name\" = 'password'"));
    assert!(s.contains("\"unsupported-type-handling\" = 'CONVERT_TO_VARCHAR'"));
    assert!(s.contains("\"oracle.connection-pool.enabled\" = 'false'"));
    assert!(!s.contains("\"connection-password\""));
    let q = create_catalog("x", Connector::SqlServer, "jdbc:sqlserver://h;encrypt=true")
        .unwrap()
        .sql;
    assert!(!q.contains("connection-pool"));
    assert_eq!(
        drop_catalog("core1").unwrap().sql,
        "DROP CATALOG IF EXISTS \"src_core1\""
    );
    assert!(drop_catalog("x\"y").is_err() || drop_catalog("x\u{0}").is_err());
    assert_eq!(
        Connector::of_driver("postgres"),
        Some(Connector::Postgresql)
    );
    assert_eq!(
        Connector::of_driver("sqlserver"),
        Some(Connector::SqlServer)
    );
    assert_eq!(Connector::of_driver("openedge"), None);
}

#[test]
fn a_load_is_one_insert_of_union_all_ranges() {
    let cols = vec![
        ("id".to_string(), "bigint".to_string()),
        ("at".to_string(), "timestamp(7)".to_string()),
    ];
    let bronze = t("lake", "loans_bronze", "loans");
    let create = create_bronze(&bronze, &cols).unwrap().sql;
    assert!(create.contains("\"at\" timestamp(6), cut DATE, _load VARCHAR"));
    assert!(create.ends_with("WITH (partitioning = ARRAY['cut', '_load'])"));
    let ranges = split(1, 100, 4);
    assert_eq!(
        ranges,
        [(1, Some(26)), (26, Some(51)), (51, Some(76)), (76, None)]
    );
    let cut = Cut::parse("2026-10-31").unwrap();
    let loans = t("src_core1", "ops", "loans");
    let s = extract(
        &bronze,
        &Source::whole(&loans),
        &cols,
        (&cut, "job-1"),
        Some(("id", &ranges)),
    )
    .unwrap()
    .sql;
    assert!(s.starts_with(
        "INSERT INTO \"lake\".\"loans_bronze\".\"loans\" (\"id\", \"at\", cut, _load) SELECT \
         CAST(\"id\" AS bigint) AS \"id\", CAST(\"at\" AS timestamp(6)) AS \"at\", \
         DATE '2026-10-31', 'job-1' FROM \"src_core1\".\"ops\".\"loans\" WHERE \"id\" >= 1"
    ));
    assert_eq!(s.matches(" UNION ALL ").count(), 3);
    assert!(s.ends_with("WHERE \"id\" >= 76"));
    let one = extract(
        &bronze,
        &Source::whole(&loans),
        &cols,
        (&cut, "job-1"),
        None,
    )
    .unwrap()
    .sql;
    assert!(!one.contains("UNION ALL") && !one.contains("WHERE"));
    assert_eq!(split(5, 5, 4), [(5, None)]);
}

/// Point 9's key ranges without a value at compile: the job reads the
/// key's range first, and each branch's bounds are bigint tokens the job
/// runner fills (amendment A1), cut as `split` cuts them.
#[test]
fn a_load_splits_by_the_keys_range_read_in_the_job() {
    let bronze = t("lake", "loans_bronze", "loans");
    let source = t("src_core1", "ops", "loans");
    let cols = [("id".to_string(), "bigint".to_string())];
    let cut = quality_rules_trino::Cut::parse("2026-10-31").unwrap();
    let whole = Source::whole(&source);
    let s = quality_rules_trino::extract_split(
        &bronze,
        &whole,
        &cols,
        (&cut, "job-1"),
        "id",
        ("key_lo", "key_hi"),
        3,
    )
    .unwrap()
    .sql;
    assert_eq!(s.matches(" UNION ALL ").count(), 2);
    assert!(s.contains(
        "WHERE \"id\" >= {{key_lo}} + 0 * (({{key_hi}} - {{key_lo}}) / 3 + 1) \
         AND \"id\" < {{key_lo}} + 1 * (({{key_hi}} - {{key_lo}}) / 3 + 1)"
    ));
    assert!(s.ends_with("WHERE \"id\" >= {{key_lo}} + 2 * (({{key_hi}} - {{key_lo}}) / 3 + 1)"));
    assert!(quality_rules_trino::extract_split(
        &bronze,
        &whole,
        &cols,
        (&cut, "j"),
        "id",
        ("x}}", "y"),
        2
    )
    .is_err());
    assert_eq!(
        quality_rules_trino::key_range(&whole, &cut, "id")
            .unwrap()
            .sql,
        "SELECT CAST(COALESCE(min(\"id\"), 0) AS BIGINT) AS lo, \
         CAST(COALESCE(max(\"id\"), 0) AS BIGINT) AS hi FROM \"src_core1\".\"ops\".\"loans\""
    );
}

/// Decision 0100: a window reads from `days` before the cut, included, to
/// the cut's day, left out, as `DATE` literals computed from the cut; the
/// predicate goes to the source with every branch of a split.
#[test]
fn a_window_reads_the_days_before_the_cut_and_not_the_cut() {
    let bronze = t("lake", "tx_bronze", "tx");
    let table = t("src_dev", "dbo", "DetalladoOperaciones");
    let cols = [
        ("IdDetalladoOperaciones".to_string(), "bigint".to_string()),
        ("FechaProceso".to_string(), "date".to_string()),
    ];
    let cut = Cut::parse("2026-12-02").unwrap();
    let windowed = Source {
        table: &table,
        window: Some(SourceWindow {
            column: "FechaProceso",
            days: 365,
            also: &[],
        }),
    };
    let edges = "\"FechaProceso\" >= DATE '2025-12-02' AND \"FechaProceso\" < DATE '2026-12-02'";
    let one = extract(&bronze, &windowed, &cols, (&cut, "job-1"), None)
        .unwrap()
        .sql;
    assert!(one.ends_with(&format!(
        "FROM \"src_dev\".\"dbo\".\"DetalladoOperaciones\" WHERE {edges}"
    )));
    let ranges = split(1, 100, 2);
    let two = extract(
        &bronze,
        &windowed,
        &cols,
        (&cut, "job-1"),
        Some(("IdDetalladoOperaciones", &ranges)),
    )
    .unwrap()
    .sql;
    assert_eq!(two.matches(edges).count(), 2);
    assert!(two.contains(&format!("< 51 AND {edges} UNION ALL ")));
    let range = quality_rules_trino::key_range(&windowed, &cut, "IdDetalladoOperaciones")
        .unwrap()
        .sql;
    assert!(range.ends_with(&format!("WHERE {edges}")));
    let leap = Cut::parse("2025-03-01").unwrap();
    let day = Source {
        window: Some(SourceWindow {
            column: "FechaProceso",
            days: 1,
            also: &[],
        }),
        ..windowed
    };
    let s = extract(&bronze, &day, &cols, (&leap, "j"), None)
        .unwrap()
        .sql;
    assert!(s.ends_with(
        "WHERE \"FechaProceso\" >= DATE '2025-02-28' AND \"FechaProceso\" < DATE '2025-03-01'"
    ));
    let bad = Source {
        window: Some(SourceWindow {
            column: "a\"b",
            days: 1,
            also: &[],
        }),
        ..windowed
    };
    assert!(extract(&bronze, &bad, &cols, (&cut, "j"), None)
        .is_ok_and(|s| s.sql.contains("\"a\"\"b\" >= ")));
}

/// Tier A (decision 0100): on Trino, a window over a date and over a
/// timestamp keeps the window's first day and the day before the cut, and
/// leaves out the day before the window, the cut's day and no date. Runs
/// when `QD_TRINO_URL` names a Trino (`lake` is a memory catalog there).
#[tokio::test]
async fn on_trino_a_window_keeps_both_edges_and_nothing_past_them() {
    let Some(base) = trino::url() else { return };
    let ns = "window_edges";
    for sql in [
        format!("CREATE SCHEMA IF NOT EXISTS lake.{ns}"),
        format!("DROP TABLE IF EXISTS lake.{ns}.tx"),
        format!("DROP TABLE IF EXISTS lake.{ns}.bronze"),
        format!("CREATE TABLE lake.{ns}.tx (id bigint, d date, ts timestamp(3))"),
        format!(
            "CREATE TABLE lake.{ns}.bronze (id bigint, d date, ts timestamp(6), cut date, _load varchar)"
        ),
        format!(
            "INSERT INTO lake.{ns}.tx VALUES \
             (1, DATE '2025-12-01', TIMESTAMP '2025-12-01 23:59:59.999'), \
             (2, DATE '2025-12-02', TIMESTAMP '2025-12-02 00:00:00.000'), \
             (3, DATE '2026-12-01', TIMESTAMP '2026-12-01 23:59:59.999'), \
             (4, DATE '2026-12-02', TIMESTAMP '2026-12-02 00:00:00.000'), \
             (5, NULL, NULL)"
        ),
    ] {
        trino::rows(&base, &sql).await;
    }
    let cols = [
        ("id".to_string(), "bigint".to_string()),
        ("d".to_string(), "date".to_string()),
        ("ts".to_string(), "timestamp(3)".to_string()),
    ];
    let (bronze, table) = (t("lake", ns, "bronze"), t("lake", ns, "tx"));
    let cut = Cut::parse("2026-12-02").unwrap();
    for (load, column) in [("by_date", "d"), ("by_timestamp", "ts")] {
        let source = Source {
            table: &table,
            window: Some(SourceWindow {
                column,
                days: 365,
                also: &[],
            }),
        };
        let s = extract(&bronze, &source, &cols, (&cut, load), None).unwrap();
        trino::rows(&base, &s.sql).await;
        let ids = trino::rows(
            &base,
            &format!("SELECT id FROM lake.{ns}.bronze WHERE _load = '{load}' ORDER BY id"),
        )
        .await;
        assert_eq!(
            ids,
            [[serde_json::json!(2)], [serde_json::json!(3)]],
            "{column}"
        );
    }
    trino::rows(&base, &format!("DROP TABLE lake.{ns}.tx")).await;
    trino::rows(&base, &format!("DROP TABLE lake.{ns}.bronze")).await;
}

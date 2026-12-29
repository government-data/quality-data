//! Phase 0 of decision 0114: what every driver-keyed choice answered
//! before the source kinds, kept here verbatim (`legacy`), and the code
//! now asked to answer the same for every input: a table of the known
//! drivers and properties over generated drivers, fields and types.

use std::collections::BTreeMap;

use proptest::prelude::*;
use quality_rules_trino::{ChangeLog, Connector, Counter};

use super::super::columns;

/// The choices as they were written before decision 0114, keyed by the
/// driver's name. Do not edit: they are the reference.
mod legacy {
    use std::collections::BTreeMap;

    use quality::mapping::same_name;
    use quality_rules_trino::{ChangeLog, Connector, Counter};

    fn flag(fields: &BTreeMap<String, String>, key: &str) -> bool {
        fields.get(key).is_some_and(|v| v == "true")
    }

    pub(super) fn connection_url(
        driver: &str,
        fields: &BTreeMap<String, String>,
    ) -> Option<String> {
        let field = |k: &str| fields.get(k).map(|v| v.trim()).filter(|v| !v.is_empty());
        let host = field("host")?;
        let port = |default: u16| field("port").map_or(default.to_string(), str::to_owned);
        let options = field("options").map(|o| o.trim_start_matches([';', '?', '&']));
        let query = |url: String| match options {
            Some(o) if !o.is_empty() => format!("{url}?{o}"),
            _ => url,
        };
        let url = match driver {
            "postgres" => query(format!(
                "jdbc:postgresql://{host}:{}/{}",
                port(5432),
                field("database")?
            )),
            "mysql" => query(format!("jdbc:mysql://{host}:{}", port(3306))),
            "oracle" => query(format!(
                "jdbc:oracle:thin:@//{host}:{}/{}",
                port(1521),
                field("service")?
            )),
            "sqlserver" => {
                let mut u = format!(
                    "jdbc:sqlserver://{host}:{};databaseName={}",
                    port(1433),
                    field("database")?
                );
                if flag(fields, "trust_server_certificate") {
                    u.push_str(";trustServerCertificate=true");
                }
                if let Some(o) = options.filter(|o| !o.is_empty()) {
                    u.push(';');
                    u.push_str(o);
                }
                u
            }
            _ => return None,
        };
        Some(url)
    }

    pub(super) fn in_database(
        driver: &str,
        fields: &BTreeMap<String, String>,
        database: Option<&str>,
    ) -> BTreeMap<String, String> {
        let mut out = fields.clone();
        if let Some(db) = database {
            let field = if driver == "oracle" {
                "service"
            } else {
                "database"
            };
            out.insert(field.into(), db.into());
        }
        out
    }

    pub(super) fn system_schemas(driver: &str) -> &'static [&'static str] {
        match driver {
            "postgres" => &["information_schema", "pg_catalog", "pg_toast"],
            "mysql" => &["information_schema", "mysql", "performance_schema", "sys"],
            "sqlserver" => &["information_schema", "sys"],
            "oracle" => &["information_schema"],
            _ => &[],
        }
    }

    pub(super) fn listable(driver: &str) -> bool {
        ["postgres", "mysql", "sqlserver", "oracle"].contains(&driver)
    }

    pub(super) fn connector(driver: &str) -> Option<Connector> {
        match driver {
            "sqlserver" => Some(Connector::SqlServer),
            "oracle" => Some(Connector::Oracle),
            "postgres" => Some(Connector::Postgresql),
            "mysql" => Some(Connector::Mysql),
            _ => None,
        }
    }

    /// The `tables` job's `DISCOVER_DATABASES && driver == "sqlserver"`.
    pub(super) fn lists_databases(driver: &str) -> bool {
        driver == "sqlserver"
    }

    /// The `fingerprint` job's engine: `Some(true)` SQL Server,
    /// `Some(false)` PostgreSQL, `None` refused `fingerprint_not_supported`.
    pub(super) fn fingerprint_sqlserver(driver: Option<&str>) -> Option<bool> {
        match driver {
            Some("sqlserver") => Some(true),
            Some("postgres") => Some(false),
            _ => None,
        }
    }

    pub(super) fn change_log<'a>(
        driver: Option<&str>,
        slot: &'a str,
    ) -> Result<ChangeLog<'a>, &'static str> {
        match driver {
            Some("sqlserver") => Ok(ChangeLog::ChangeTracking),
            Some("postgres") => Ok(ChangeLog::LogicalDecoding { slot }),
            _ => Err("cdc_not_supported"),
        }
    }

    pub(super) fn counter<'a>(
        listed: &'a [(String, String)],
        version: &'a str,
        driver: Option<&str>,
    ) -> Result<Counter<'a>, &'static str> {
        let (name, ty) = listed
            .iter()
            .find(|(n, _)| same_name(version, n))
            .ok_or("version_column_not_listed")?;
        let ty = ty.to_ascii_lowercase();
        if ty.starts_with("varbinary") && driver == Some("sqlserver") {
            return Ok(Counter::RowVersion { source: version });
        }
        let integer = ["tinyint", "smallint", "integer", "bigint"].contains(&ty.as_str())
            || (ty.starts_with("decimal(") && ty.ends_with(",0)"));
        if integer {
            Ok(Counter::Increasing { listed: name })
        } else {
            Err("version_column_not_a_counter")
        }
    }
}

const KNOWN: [&str; 4] = ["postgres", "mysql", "sqlserver", "oracle"];

/// Drivers: the known ones, near misses and anything.
fn drivers() -> impl Strategy<Value = String> {
    prop_oneof![
        3 => proptest::sample::select(&KNOWN[..]).prop_map(str::to_owned),
        1 => proptest::sample::select(
            &["openedge", "postgresql", "SQLServer", "Oracle", " mysql", ""][..]
        )
        .prop_map(str::to_owned),
        1 => "[a-z_]{0,10}",
    ]
}

/// Values a field may hold, saved or not: blanks, padding, options in
/// each driver's style, flags and anything printable.
fn values() -> impl Strategy<Value = String> {
    prop_oneof![
        proptest::sample::select(
            &[
                "",
                " ",
                "db",
                " db.example ",
                "5432",
                "70000",
                "?ssl=true",
                ";encrypt=false",
                "&a=b",
                "?",
                ";",
                "true",
                "false",
                "TRUE",
                "ORCL",
                "DMTransaccional",
            ][..]
        )
        .prop_map(str::to_owned),
        "[ -~]{0,12}",
    ]
}

fn fields() -> impl Strategy<Value = BTreeMap<String, String>> {
    let keys = proptest::sample::select(
        &[
            "host",
            "port",
            "database",
            "service",
            "options",
            "trust_server_certificate",
            "owner",
            "user",
            "password",
        ][..],
    );
    proptest::collection::btree_map(keys.prop_map(str::to_owned), values(), 0..9)
}

/// Types as Trino lists them, in any case.
fn types() -> impl Strategy<Value = String> {
    prop_oneof![
        proptest::sample::select(
            &[
                "varbinary",
                "VARBINARY",
                "varbinary(8)",
                "bigint",
                "integer",
                "smallint",
                "tinyint",
                "decimal(10,0)",
                "DECIMAL(38,0)",
                "decimal(10,2)",
                "varchar",
                "timestamp(3)",
            ][..]
        )
        .prop_map(str::to_owned),
        "[a-z(),0-9]{0,14}",
    ]
}

#[test]
fn every_known_driver_answers_as_before() {
    for d in KNOWN.iter().copied().chain(["openedge", "", "excel"]) {
        assert_eq!(
            quality::source_tables::system_schemas(d),
            legacy::system_schemas(d),
            "{d}"
        );
        assert_eq!(
            quality::source_tables::listable(d),
            legacy::listable(d),
            "{d}"
        );
        assert_eq!(Connector::of_driver(d), legacy::connector(d), "{d}");
        assert_eq!(super::lists_databases(d), legacy::lists_databases(d), "{d}");
        assert_eq!(
            super::fingerprint_engine(Some(d))
                .ok()
                .map(|e| e == quality_jobs::Engine::SqlServer),
            legacy::fingerprint_sqlserver(Some(d)),
            "{d}"
        );
    }
    assert_eq!(
        super::fingerprint_engine(None).unwrap_err().0,
        "fingerprint_not_supported"
    );
    // Spelled out: the reference itself, for the reader.
    assert_eq!(
        legacy::system_schemas("sqlserver"),
        ["information_schema", "sys"]
    );
    assert_eq!(legacy::connector("postgres"), Some(Connector::Postgresql));
    assert!(legacy::lists_databases("sqlserver") && !legacy::lists_databases("postgres"));
    assert_eq!(legacy::fingerprint_sqlserver(Some("mysql")), None);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]

    #[test]
    fn the_catalog_s_url_and_database_are_as_before(
        driver in drivers(),
        fields in fields(),
        database in proptest::option::of("[A-Za-z0-9 _-]{1,12}"),
    ) {
        prop_assert_eq!(
            quality::source_catalog::connection_url(&driver, &fields),
            legacy::connection_url(&driver, &fields)
        );
        prop_assert_eq!(
            quality::source_catalog::in_database(&driver, &fields, database.as_deref()),
            legacy::in_database(&driver, &fields, database.as_deref())
        );
    }

    #[test]
    fn the_listing_s_schemas_and_connector_are_as_before(driver in drivers()) {
        prop_assert_eq!(
            quality::source_tables::system_schemas(&driver),
            legacy::system_schemas(&driver)
        );
        prop_assert_eq!(
            quality::source_tables::listable(&driver),
            legacy::listable(&driver)
        );
        prop_assert_eq!(Connector::of_driver(&driver), legacy::connector(&driver));
        prop_assert_eq!(
            super::lists_databases(&driver),
            legacy::lists_databases(&driver)
        );
        prop_assert_eq!(
            super::fingerprint_engine(Some(&driver))
                .ok()
                .map(|e| e == quality_jobs::Engine::SqlServer),
            legacy::fingerprint_sqlserver(Some(&driver))
        );
    }

    #[test]
    fn the_change_log_and_the_counter_are_as_before(
        driver in proptest::option::of(drivers()),
        slot in "qd_[a-z]{1,8}",
        listed in proptest::collection::vec(("[a-zA-Z]{1,3}", types()), 0..4),
        version in "[a-zA-Z]{1,3}",
    ) {
        let d = driver.as_deref();
        prop_assert_eq!(
            super::change_log(d, &slot).map_err(|e| e.0),
            legacy::change_log(d, &slot)
        );
        prop_assert_eq!(
            columns::counter(&listed, &version, d),
            legacy::counter(&listed, &version, d)
        );
    }
}

#[test]
fn the_types_compare_as_values() {
    // `ChangeLog` and `Counter` keep `PartialEq` (the properties need it).
    assert_eq!(ChangeLog::ChangeTracking, ChangeLog::ChangeTracking);
    assert_ne!(
        Counter::Increasing { listed: "a" },
        Counter::RowVersion { source: "a" }
    );
}

/// Every SQL kind tells which engine it reaches; a files source has none.
#[test]
fn every_sql_kind_says_which_engine_it_reaches() {
    for d in ["sqlserver", "postgres", "mysql", "oracle"] {
        assert!(super::engine_identity(d).is_some(), "{d}");
    }
    assert!(super::engine_identity("files").is_none());
    assert!(super::engine_identity("nope").is_none());
}

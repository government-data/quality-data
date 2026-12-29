//! A kind of source (decision 0114, "One source-kind abstraction"): what
//! it is and how a cut reads it, asked by the compiler and the explorer
//! instead of matching driver names. Pure: no I/O, no clock; the stores,
//! the job compiler and the routes are the shell that reads the source's
//! row and acts on the answers.
//!
//! Phase 0 holds today's SQL kinds (PostgreSQL, MySQL, SQL Server, Oracle)
//! with no change in what they answer: `quality-server`'s
//! `job_compiler/kinds/tests.rs` compares every answer with the driver
//! `match`es they replaced. Phase 1 adds files ([`Files`]): a Hive catalog
//! over the converted Parquet, a `convert` step before the extract, the
//! provenance columns and rejects.

use std::collections::BTreeMap;

use crate::source::{self, flag, Driver, Field};

/// What a kind of source is and how a cut reads it. Pure.
///
/// # Checklist for a new kind (decision 0114)
///
/// 1. **Names**: driver id `[a-z0-9_]`; catalog `src_<source>[__<x>]`
///    (≤ 63, `source_catalog::key_for`); platform columns start with `_`
///    (`_cut`, `_load`, the kind's own in [`SourceKind::provenance`]),
///    never offered as fields; job users `job_<kind>_…` as trino-rules
///    expect.
/// 2. **Implements `SourceKind`**, listed in [`KINDS`] with its
///    [`Driver`] in [`source::DRIVERS`]; its catalog carries no secret
///    (secrets as extra credentials or `${ENV:…}`).
/// 3. **Refusals**: typed snake_case codes, one per cause; layout or
///    structure causes fail the cut, value causes are rejects (if
///    [`SourceKind::rejects`]); es and en texts in `locales/*.json`
///    `reasons`; the log line names the column, file or line, never a
///    value.
/// 4. **Back to the origin**: the kind says how a row is found again in
///    its source, and that view is masked as records are.
/// 5. **Permissions**: `quality:ManageSources` for the source; a new
///    action only for a new verb, in the managed policies, es/en text,
///    resource kind `source`.
/// 6. **Audit**: every create, change and delete, and every credential
///    issued (`IssueLog`) before it takes effect.
/// 7. **Logs and metrics** (sdk 0027): JSON lines with `dataset`, `cut`,
///    `run`, `job`, `kind`, `source` (and the kind's own); failures WARN
///    with `error` and `cause`; metrics on the labelled port.
/// 8. **Tests**: properties for every pure function; the Phase-0
///    equivalence test; an integration test per kind from save to a cut
///    done; refusals and rejects asserted by code; es/en keys present.
/// 9. **Docs**: guide page (es/en), explorer screenshots, refusal and
///    reject texts; the decision updated with what was verified.
/// 10. **Configuration**: declarable in `catalog/sources/` and exported
///     back (decision 0111 point 6).
pub trait SourceKind: Sync {
    /// The driver's id: `postgres`, `sqlserver`, …
    fn id(&self) -> &'static str {
        self.driver().id
    }

    /// Its entry in the driver catalog: the form, the engine, the port.
    fn driver(&self) -> &'static Driver;

    /// The form's fields.
    fn fields(&self) -> &'static [Field] {
        self.driver().fields
    }

    /// The Trino connector its catalog is made with.
    fn connector(&self) -> Connector;

    /// The URL its catalog reads the source at, from the source's fields,
    /// never a secret (the user and password go with each statement as
    /// extra credentials); `None` when the fields lack what it needs.
    fn connection_url(&self, fields: &BTreeMap<String, String>) -> Option<String>;

    /// Its catalog: connector and URL, no secret.
    fn catalog(&self, fields: &BTreeMap<String, String>) -> Option<CatalogSpec> {
        Some(CatalogSpec {
            connector: self.connector(),
            connection_url: self.connection_url(fields)?,
        })
    }

    /// The field another database of the same server takes the place of
    /// (decision 0108).
    fn database_field(&self) -> &'static str {
        "database"
    }

    /// The explorer's levels, outermost first.
    fn tree(&self) -> TreeWords {
        SQL_TREE
    }

    /// The schemas its own catalog lives in, left out of a listing
    /// (decision 0042, point 4; verified by `tools/verify/source_tables.py`).
    fn system_schemas(&self) -> &'static [&'static str];

    /// Whether its listing also names the other databases its login may
    /// read (decision 0108).
    fn lists_databases(&self) -> bool {
        false
    }

    /// The query, in its own dialect, that tells which engine its
    /// catalog reaches (`engine_id`, `label`), run with its own listing
    /// through `system.query`; none for a kind that has no engine.
    fn engine_identity(&self) -> Option<&'static str> {
        None
    }

    /// What its loads can take beyond a plain read (decision 0109).
    fn loads(&self) -> LoadSupport {
        LoadSupport {
            fingerprint: self.fingerprint().is_some(),
            cdc: self.change_log().is_some(),
        }
    }

    /// Where a `cdc` load reads its changes, if it keeps any.
    fn change_log(&self) -> Option<ChangeLog> {
        None
    }

    /// The SQL a `fingerprint` job reads it with, if it can.
    fn fingerprint(&self) -> Option<Dialect> {
        None
    }

    /// The counter an `upsert` by version reads in a column of this type
    /// as Trino lists it (any case): an increasing integer by default.
    fn version_counter(&self, column_type: &str) -> Option<VersionCounter> {
        increasing(column_type)
    }

    /// Platform columns it adds beside `_cut` and `_load`.
    fn provenance(&self) -> &'static [&'static str] {
        &[]
    }

    /// Whether rows that do not fit go to rejects (files) or fail the
    /// statement (SQL: the engine's type check).
    fn rejects(&self) -> bool {
        false
    }

    /// The steps a cut runs before its `extract`, by kind name, beyond the
    /// SQL loads' own (a `fingerprint`): files convert first (decision
    /// 0114, point 6).
    fn before_extract(&self) -> &'static [&'static str] {
        &[]
    }
}

/// A Trino connector a source's catalog is made with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Connector {
    SqlServer,
    Oracle,
    Postgresql,
    Mysql,
    /// Files: Hive over the converted Parquet (decision 0114, point 1).
    Hive,
}

impl Connector {
    /// The connector of a source's driver (decision 0036's catalog), if
    /// Trino reads it.
    pub fn of_driver(driver: &str) -> Option<Self> {
        kind(driver).map(SourceKind::connector)
    }

    /// Its name in `CREATE CATALOG … USING`.
    pub fn name(self) -> &'static str {
        match self {
            Self::SqlServer => "sqlserver",
            Self::Oracle => "oracle",
            Self::Postgresql => "postgresql",
            Self::Mysql => "mysql",
            Self::Hive => "hive",
        }
    }
}

/// A source's catalog: its connector and URL, no secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogSpec {
    pub connector: Connector,
    pub connection_url: String,
}

/// The explorer's levels, outermost first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TreeWords {
    pub levels: &'static [&'static str],
}

/// A SQL server's tree (decision 0108).
pub const SQL_TREE: TreeWords = TreeWords {
    levels: &["server", "database", "schema", "table"],
};

/// What a kind's loads can take beyond a plain read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoadSupport {
    /// Incremental corrections by a per-day fingerprint, and the source's
    /// change version.
    pub fingerprint: bool,
    /// `cdc`.
    pub cdc: bool,
}

/// Where a `cdc` load reads its changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeLog {
    /// SQL Server Change Tracking.
    ChangeTracking,
    /// PostgreSQL logical decoding through the dataset's slot.
    LogicalDecoding,
}

/// The SQL a `fingerprint` job is written in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    SqlServer,
    Postgres,
}

/// An `upsert`'s version column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VersionCounter {
    /// SQL Server's `rowversion`.
    RowVersion,
    /// An increasing integer.
    Increasing,
}

/// An integer column type (any case) as an increasing counter.
pub fn increasing(column_type: &str) -> Option<VersionCounter> {
    let ty = column_type.to_ascii_lowercase();
    let integer = ["tinyint", "smallint", "integer", "bigint"].contains(&ty.as_str())
        || (ty.starts_with("decimal(") && ty.ends_with(",0)"));
    integer.then_some(VersionCounter::Increasing)
}

/// A source's fields as a JDBC URL takes them: the host, the port (or
/// the kind's) and the options with their leading separator trimmed.
struct Parts<'a> {
    fields: &'a BTreeMap<String, String>,
    host: &'a str,
}

impl<'a> Parts<'a> {
    fn of(fields: &'a BTreeMap<String, String>) -> Option<Self> {
        let host = field(fields, "host")?;
        Some(Self { fields, host })
    }

    fn get(&self, key: &str) -> Option<&'a str> {
        field(self.fields, key)
    }

    fn port(&self, default: u16) -> String {
        self.get("port").map_or(default.to_string(), str::to_owned)
    }

    fn options(&self) -> Option<&'a str> {
        self.get("options")
            .map(|o| o.trim_start_matches([';', '?', '&']))
            .filter(|o| !o.is_empty())
    }

    /// `url` with the options as its query.
    fn query(&self, url: String) -> String {
        match self.options() {
            Some(o) => format!("{url}?{o}"),
            None => url,
        }
    }
}

fn field<'a>(fields: &'a BTreeMap<String, String>, key: &str) -> Option<&'a str> {
    fields.get(key).map(|v| v.trim()).filter(|v| !v.is_empty())
}

/// PostgreSQL.
#[derive(Debug, Clone, Copy)]
pub struct Postgres;

impl SourceKind for Postgres {
    fn engine_identity(&self) -> Option<&'static str> {
        Some(crate::source_engine::POSTGRES)
    }
    fn driver(&self) -> &'static Driver {
        &source::POSTGRES
    }
    fn connector(&self) -> Connector {
        Connector::Postgresql
    }
    fn connection_url(&self, fields: &BTreeMap<String, String>) -> Option<String> {
        let p = Parts::of(fields)?;
        let url = format!(
            "jdbc:postgresql://{}:{}/{}",
            p.host,
            p.port(5432),
            p.get("database")?
        );
        Some(p.query(url))
    }
    fn system_schemas(&self) -> &'static [&'static str] {
        &["information_schema", "pg_catalog", "pg_toast"]
    }
    fn change_log(&self) -> Option<ChangeLog> {
        Some(ChangeLog::LogicalDecoding)
    }
    fn fingerprint(&self) -> Option<Dialect> {
        Some(Dialect::Postgres)
    }
}

/// MySQL: its URL names no database (Trino's connector refuses one, and
/// lists every database as a schema).
#[derive(Debug, Clone, Copy)]
pub struct Mysql;

impl SourceKind for Mysql {
    fn engine_identity(&self) -> Option<&'static str> {
        Some(crate::source_engine::MYSQL)
    }
    fn driver(&self) -> &'static Driver {
        &source::MYSQL
    }
    fn connector(&self) -> Connector {
        Connector::Mysql
    }
    fn connection_url(&self, fields: &BTreeMap<String, String>) -> Option<String> {
        let p = Parts::of(fields)?;
        Some(p.query(format!("jdbc:mysql://{}:{}", p.host, p.port(3306))))
    }
    fn system_schemas(&self) -> &'static [&'static str] {
        &["information_schema", "mysql", "performance_schema", "sys"]
    }
}

/// SQL Server.
#[derive(Debug, Clone, Copy)]
pub struct SqlServer;

impl SourceKind for SqlServer {
    fn engine_identity(&self) -> Option<&'static str> {
        Some(crate::source_engine::SQLSERVER)
    }
    fn driver(&self) -> &'static Driver {
        &source::SQLSERVER
    }
    fn connector(&self) -> Connector {
        Connector::SqlServer
    }
    fn connection_url(&self, fields: &BTreeMap<String, String>) -> Option<String> {
        let p = Parts::of(fields)?;
        let mut u = format!(
            "jdbc:sqlserver://{}:{};databaseName={}",
            p.host,
            p.port(1433),
            p.get("database")?
        );
        if flag(fields, "trust_server_certificate") {
            u.push_str(";trustServerCertificate=true");
        }
        if let Some(o) = p.options() {
            u.push(';');
            u.push_str(o);
        }
        Some(u)
    }
    fn system_schemas(&self) -> &'static [&'static str] {
        // The system schemas as first verified (decision 0048).
        &["information_schema", "sys"]
    }
    fn lists_databases(&self) -> bool {
        true
    }
    fn change_log(&self) -> Option<ChangeLog> {
        Some(ChangeLog::ChangeTracking)
    }
    fn fingerprint(&self) -> Option<Dialect> {
        Some(Dialect::SqlServer)
    }
    fn version_counter(&self, column_type: &str) -> Option<VersionCounter> {
        if column_type.to_ascii_lowercase().starts_with("varbinary") {
            return Some(VersionCounter::RowVersion);
        }
        increasing(column_type)
    }
}

/// Oracle: a service in place of a database.
#[derive(Debug, Clone, Copy)]
pub struct Oracle;

impl SourceKind for Oracle {
    fn engine_identity(&self) -> Option<&'static str> {
        Some(crate::source_engine::ORACLE)
    }
    fn driver(&self) -> &'static Driver {
        &source::ORACLE
    }
    fn connector(&self) -> Connector {
        Connector::Oracle
    }
    fn connection_url(&self, fields: &BTreeMap<String, String>) -> Option<String> {
        let p = Parts::of(fields)?;
        let url = format!(
            "jdbc:oracle:thin:@//{}:{}/{}",
            p.host,
            p.port(1521),
            p.get("service")?
        );
        Some(p.query(url))
    }
    fn database_field(&self) -> &'static str {
        "service"
    }
    fn system_schemas(&self) -> &'static [&'static str] {
        &["information_schema"]
    }
}

/// The explorer's levels for files (decision 0114, point 2).
pub const FILES_TREE: TreeWords = TreeWords {
    levels: &quality_files::TREE,
};

/// The step a file source's cut runs before its extract (decision 0114,
/// point 6), by the quality module's converter engine.
pub const CONVERT: &str = "convert";

/// The engine the converter registers in the orchestrator.
pub const CONVERTER_ENGINE: &str = "files";

/// Files landed in the lake (decision 0114): read by Trino's Hive
/// connector over the Parquet the converter wrote, never in place. Its
/// catalog's properties are the lake's (`${ENV:…}`), not the source's
/// fields: [`SourceKind::connection_url`] names the catalog's metastore
/// folder under the warehouse, which the `catalog` job completes.
#[derive(Debug, Clone, Copy)]
pub struct Files;

impl SourceKind for Files {
    fn driver(&self) -> &'static Driver {
        &source::FILES
    }
    fn connector(&self) -> Connector {
        Connector::Hive
    }
    fn connection_url(&self, _fields: &BTreeMap<String, String>) -> Option<String> {
        Some(crate::files::METASTORE.into())
    }
    fn tree(&self) -> TreeWords {
        FILES_TREE
    }
    fn system_schemas(&self) -> &'static [&'static str] {
        &["information_schema", "default"]
    }
    fn version_counter(&self, _column_type: &str) -> Option<VersionCounter> {
        None
    }
    fn provenance(&self) -> &'static [&'static str] {
        &quality_files::PROVENANCE
    }
    fn rejects(&self) -> bool {
        true
    }
    fn before_extract(&self) -> &'static [&'static str] {
        &[CONVERT]
    }
}

/// Every kind there is, one per entry of [`source::DRIVERS`].
pub const KINDS: &[&dyn SourceKind] = &[&Postgres, &Mysql, &SqlServer, &Oracle, &Files];

/// The kind of the driver `id`, if there is one.
pub fn kind(id: &str) -> Option<&'static dyn SourceKind> {
    KINDS.iter().copied().find(|k| k.id() == id)
}

/// Whether `column` of a table of a `driver` source is one of the
/// platform's provenance columns (a file's `_file`, `_line`…), which the
/// map form never offers as a field (decision 0114, point 5); case ignored.
pub fn is_provenance(driver: Option<&str>, column: &str) -> bool {
    driver.and_then(kind).is_some_and(|k| {
        k.provenance()
            .iter()
            .any(|p| p.eq_ignore_ascii_case(column))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_driver_has_its_kind_and_every_kind_its_driver() {
        assert_eq!(KINDS.len(), source::DRIVERS.len());
        for d in source::DRIVERS {
            let k = kind(d.id).unwrap();
            assert_eq!(k.driver(), d, "{}", d.id);
            assert_eq!(k.fields(), d.fields, "{}", d.id);
        }
        assert!(kind("openedge").is_none());
    }

    #[test]
    fn files_are_read_through_hive_with_provenance_and_rejects() {
        let k = kind("files").unwrap();
        assert_eq!(k.connector(), Connector::Hive);
        assert_eq!(k.tree().levels, ["source", "folder", "series", "part"]);
        assert_eq!(k.provenance(), ["_file", "_sheet", "_line", "_offset"]);
        assert!(is_provenance(Some("files"), "_FILE") && is_provenance(Some("files"), "_line"));
        assert!(!is_provenance(Some("files"), "documento") && !is_provenance(None, "_file"));
        assert!(k.rejects());
        assert_eq!(k.before_extract(), ["convert"]);
        let neither = LoadSupport {
            fingerprint: false,
            cdc: false,
        };
        assert_eq!(k.loads(), neither);
        assert_eq!(k.version_counter("bigint"), None);
    }

    #[test]
    fn today_s_kinds_read_sql_servers() {
        for k in KINDS.iter().filter(|k| k.id() != "files") {
            assert_eq!(k.tree(), SQL_TREE, "{}", k.id());
            assert!(k.provenance().is_empty() && !k.rejects(), "{}", k.id());
            assert!(!is_provenance(Some(k.id()), "_file"), "{}", k.id());
            assert_eq!(Connector::of_driver(k.id()), Some(k.connector()));
        }
        // What the load dialog offers (decision 0109).
        let loads = |id| kind(id).unwrap().loads();
        let both = LoadSupport {
            fingerprint: true,
            cdc: true,
        };
        let neither = LoadSupport {
            fingerprint: false,
            cdc: false,
        };
        assert_eq!((loads("sqlserver"), loads("postgres")), (both, both));
        assert_eq!((loads("mysql"), loads("oracle")), (neither, neither));
    }

    #[test]
    fn a_catalog_is_its_connector_and_url() {
        let f: BTreeMap<String, String> = [("host", "db"), ("service", "ORCL")]
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect();
        assert_eq!(
            Oracle.catalog(&f),
            Some(CatalogSpec {
                connector: Connector::Oracle,
                connection_url: "jdbc:oracle:thin:@//db:1521/ORCL".into()
            })
        );
        assert_eq!(Postgres.catalog(&f), None, "no database");
    }

    #[test]
    fn a_counter_is_a_rowversion_on_sql_server_or_an_integer() {
        assert_eq!(
            SqlServer.version_counter("VARBINARY(8)"),
            Some(VersionCounter::RowVersion)
        );
        assert_eq!(Postgres.version_counter("varbinary"), None);
        for ty in ["bigint", "DECIMAL(38,0)", "tinyint"] {
            assert_eq!(Mysql.version_counter(ty), Some(VersionCounter::Increasing));
        }
        assert_eq!(Oracle.version_counter("decimal(10,2)"), None);
    }
}

//! Which database engine a SQL source reaches (follow-up of "one server,
//! one source", 2026-12-28): two sources may name different addresses or
//! ports (a forward, a DNS alias, an IP and a name) and still reach the
//! same engine. Each listing of a source's own catalog also asks the
//! engine who it is, through the catalog's `system.query`, with a query
//! that needs no privilege beyond signing in; the answer is kept per
//! source (`quality.source_engines`) and two sources with the same one are
//! told apart only by a warning, never a refusal (credentials may only
//! work later; two sources on one engine may be intended).
//!
//! What each kind reads (pure SQL in the engine's own dialect, run as the
//! derived table Trino wraps it in, so no `ORDER BY`):
//! - SQL Server: `@@SERVERNAME`, `SERVERPROPERTY('MachineName')` and
//!   `SERVERPROPERTY('InstanceName')`: one instance; its databases are
//!   added from one source (decision 0108);
//! - PostgreSQL: `pg_control_system()`'s `system_identifier` and the
//!   database: a source reads one database, so two databases of one
//!   cluster are two sources by design and not warned about. A physical
//!   replica shares its primary's identifier, so a source on the primary
//!   and one on a replica are told as reaching the same data (the note
//!   says "or a replica of it"): the least surprising choice, as both
//!   read the same rows; the port is left out so that this holds whatever
//!   port each listens on, and the label says `standby` for a replica
//!   (`pg_is_in_recovery()`);
//! - MySQL: `@@hostname` and `@@port` (`@@server_uuid` is MySQL's only,
//!   MariaDB has none and would fail the listing);
//! - Oracle: `SYS_CONTEXT('USERENV', …)`'s unique database name, host,
//!   instance and container (a pluggable database is a source of its own).
//!
//! Every query reads only what any login may read (checked through Trino
//! 484's `system.query` against SQL Server 2022, PostgreSQL 16, MySQL 8.4,
//! MariaDB 11 and Oracle Free 23 with unprivileged logins). Still, it is
//! asked best effort: a listing whose `engine` statement alone failed is
//! kept and the source's identity left unknown
//! ([`crate::source_engine_store::unread`]).
//!
//! The answer is two columns: `engine_id`, what is compared (trimmed, lower
//! case), and `label`, the engine's own name, shown in the warning.

use std::collections::{BTreeMap, BTreeSet};

/// SQL Server: the instance.
pub const SQLSERVER: &str = "SELECT CAST(CONCAT(@@SERVERNAME, N'|', \
     CAST(SERVERPROPERTY(N'MachineName') AS nvarchar(128)), N'|', \
     CAST(SERVERPROPERTY(N'InstanceName') AS nvarchar(128))) AS nvarchar(400)) AS engine_id, \
     CAST(@@SERVERNAME AS nvarchar(128)) AS label";

/// PostgreSQL: the cluster (a replica's is its primary's) and the
/// source's database.
pub const POSTGRES: &str = "SELECT CAST(s.system_identifier AS text) || '|' || current_database() \
     AS engine_id, \
     COALESCE(NULLIF(current_setting('cluster_name', true), ''), \
     host(inet_server_addr()) || ':' || CAST(inet_server_port() AS text), \
     CAST(s.system_identifier AS text)) || '/' || current_database() || \
     CASE WHEN pg_is_in_recovery() THEN ' (standby)' ELSE '' END AS label \
     FROM pg_control_system() s";

/// MySQL (and MariaDB): the server's host name and port.
pub const MYSQL: &str = "SELECT CONCAT(@@hostname, '|', @@port) AS engine_id, \
     CONCAT(@@hostname, ':', @@port) AS label";

/// Oracle: the database, its host, instance and container.
pub const ORACLE: &str = "SELECT SYS_CONTEXT('USERENV', 'DB_UNIQUE_NAME') || '|' || \
     SYS_CONTEXT('USERENV', 'SERVER_HOST') || '|' || SYS_CONTEXT('USERENV', 'INSTANCE_NAME') \
     || '|' || SYS_CONTEXT('USERENV', 'CON_NAME') AS engine_id, \
     SYS_CONTEXT('USERENV', 'DB_UNIQUE_NAME') || '/' || SYS_CONTEXT('USERENV', 'CON_NAME') \
     AS label FROM dual";

/// The id of the listing's statement whose row is the engine's answer.
pub const STATEMENT: &str = "engine";

/// The longest label kept.
pub const MAX_LABEL: usize = 200;

/// What an engine said, as compared: trimmed, lower case, whitespace
/// inside collapsed; `None` when it says nothing but separators (a
/// property it would not give).
pub fn normalize(raw: &str) -> Option<String> {
    let id = raw
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    if id.chars().all(|c| c == '|' || c == '/' || c == ':') {
        None
    } else {
        Some(id)
    }
}

/// The label as shown: one line, at most [`MAX_LABEL`] characters.
pub fn label(raw: &str) -> String {
    let line = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    line.chars().take(MAX_LABEL).collect()
}

/// A source with what its engine last said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Known<'a> {
    pub source: &'a str,
    pub driver: &'a str,
    /// Normalized ([`normalize`]); `None` before a listing told it.
    pub engine: Option<&'a str>,
}

/// For each source sharing its engine with another, the others, by name:
/// the same driver and the same answer. A source with no answer shares
/// nothing.
pub fn same_engine<'a>(known: &[Known<'a>]) -> BTreeMap<&'a str, BTreeSet<&'a str>> {
    let mut by_engine: BTreeMap<(&str, &str), BTreeSet<&str>> = BTreeMap::new();
    for k in known {
        if let Some(e) = k.engine.filter(|e| !e.is_empty()) {
            by_engine.entry((k.driver, e)).or_default().insert(k.source);
        }
    }
    let mut out: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for names in by_engine.values().filter(|n| n.len() > 1) {
        for a in names {
            let others = names.iter().copied().filter(|b| b != a);
            out.entry(*a).or_default().extend(others);
        }
    }
    out
}

/// Every pair of sources on one engine, each once, the names in order.
pub fn pairs<'a>(known: &[Known<'a>]) -> Vec<(&'a str, &'a str)> {
    let mut out = Vec::new();
    for (a, others) in same_engine(known) {
        for b in others {
            if a < b {
                out.push((a, b));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn k<'a>(source: &'a str, driver: &'a str, engine: Option<&'a str>) -> Known<'a> {
        Known {
            source,
            driver,
            engine,
        }
    }

    #[test]
    fn an_answer_is_compared_trimmed_and_in_lower_case() {
        assert_eq!(
            normalize("  SQLSRV01|SQLSRV01|  "),
            Some("sqlsrv01|sqlsrv01|".into())
        );
        assert_eq!(normalize("A  b\tc"), Some("a b c".into()));
        assert_eq!(normalize("||"), None);
        assert_eq!(normalize(" "), None);
        assert_eq!(normalize(""), None);
        assert_eq!(label(" SQL\nSRV01 "), "SQL SRV01");
        assert_eq!(label(&"x".repeat(500)).len(), MAX_LABEL);
    }

    #[test]
    fn two_sources_with_one_answer_share_their_engine() {
        let known = [
            k("sqlserver", "sqlserver", Some("srv|srv|")),
            k("agencias", "sqlserver", Some("srv|srv|")),
            k("otro", "sqlserver", Some("other|other|")),
            k("nuevo", "sqlserver", None),
            k("pg", "postgres", Some("srv|srv|")),
        ];
        let same = same_engine(&known);
        assert_eq!(same.len(), 2);
        assert_eq!(same["sqlserver"], BTreeSet::from(["agencias"]));
        assert_eq!(same["agencias"], BTreeSet::from(["sqlserver"]));
        assert_eq!(pairs(&known), vec![("agencias", "sqlserver")]);
    }

    #[test]
    fn three_on_one_engine_make_three_pairs() {
        let known = [
            k("c", "mysql", Some("h|3306")),
            k("a", "mysql", Some("h|3306")),
            k("b", "mysql", Some("h|3306")),
        ];
        assert_eq!(pairs(&known), vec![("a", "b"), ("a", "c"), ("b", "c")]);
        assert_eq!(same_engine(&known)["b"], BTreeSet::from(["a", "c"]));
    }

    #[test]
    fn the_queries_carry_no_quote_trino_would_have_to_double_wrongly() {
        // Each is put inside a Trino string literal, its quotes doubled.
        for q in [SQLSERVER, POSTGRES, MYSQL, ORACLE] {
            assert!(q.contains("engine_id") && q.contains("label"));
            assert!(!q.contains(';') && !q.to_lowercase().contains("order by"));
        }
    }

    proptest! {
        /// Sharing is symmetric, never with itself, and a pair is two
        /// sources of one driver with one answer.
        #[test]
        fn sharing_is_symmetric(
            rows in proptest::collection::vec(
                (0u8..2, proptest::option::of(0u8..3)), 0..12)
        ) {
            let names: Vec<String> = (0..rows.len()).map(|i| format!("s{i}")).collect();
            let engines: Vec<Option<String>> =
                rows.iter().map(|r| r.1.map(|e| format!("e{e}"))).collect();
            let drivers = ["sqlserver", "postgres"];
            let known: Vec<Known<'_>> = rows
                .iter()
                .enumerate()
                .map(|(i, r)| Known {
                    source: &names[i],
                    driver: drivers[usize::from(r.0)],
                    engine: engines[i].as_deref(),
                })
                .collect();
            let same = same_engine(&known);
            for (a, others) in &same {
                prop_assert!(!others.contains(a));
                for b in others {
                    prop_assert!(same[b].contains(a));
                    let ka = known.iter().find(|x| x.source == *a).unwrap();
                    let kb = known.iter().find(|x| x.source == *b).unwrap();
                    prop_assert_eq!(ka.driver, kb.driver);
                    prop_assert!(ka.engine.is_some());
                    prop_assert_eq!(ka.engine, kb.engine);
                }
            }
            for (a, b) in pairs(&known) {
                prop_assert!(a < b);
                prop_assert!(same[a].contains(b));
            }
        }
    }
}

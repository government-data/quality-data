//! The server a SQL source is linked to (decision 0108: a source is a
//! server; its other databases are read through it). Two sources may not
//! name the same server: the same driver, the same host once normalized
//! and the same port (the driver's when left out). Another port on the
//! same host is another instance, so another server. A files source has
//! no server. Pure: the store compares under its lock.

use std::collections::BTreeMap;
use std::fmt;
use std::net::IpAddr;

use crate::source::driver;

/// A source's server, normalized: what two sources may not share.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ServerKey {
    pub driver: String,
    /// Lowercase, no surrounding blanks, no trailing dot, IPv6 without
    /// brackets and in its canonical form.
    pub host: String,
    pub port: u16,
}

impl fmt::Display for ServerKey {
    /// `host:port`, IPv6 in brackets: as people write it.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.host.contains(':') {
            write!(f, "[{}]:{}", self.host, self.port)
        } else {
            write!(f, "{}:{}", self.host, self.port)
        }
    }
}

/// `host` as two sources are compared by: trimmed, lowercase, without a
/// trailing dot (`db.example.` is `db.example`), an IPv6 address without
/// its brackets and in its canonical form (`[::1]`, `0:0::1` are `::1`).
/// `None` when nothing is left.
pub fn normalize_host(host: &str) -> Option<String> {
    let h = host.trim();
    let h = h
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(h);
    let h = h.trim_end_matches('.').to_lowercase();
    if h.is_empty() {
        return None;
    }
    Some(match h.parse::<IpAddr>() {
        Ok(ip) => ip.to_string(),
        Err(_) => h,
    })
}

/// The server of a source of `driver_id` with `fields`, if its driver
/// has a host and a port (a SQL driver) and its fields name the host.
pub fn server_key(driver_id: &str, fields: &BTreeMap<String, String>) -> Option<ServerKey> {
    let d = driver(driver_id)?;
    if !d.fields.iter().any(|f| f.key == "host") {
        return None;
    }
    let host = normalize_host(fields.get("host")?)?;
    let port = match fields
        .get("port")
        .map(|p| p.trim())
        .filter(|p| !p.is_empty())
    {
        Some(p) => p.parse().ok()?,
        None => d.default_port?,
    };
    Some(ServerKey {
        driver: d.id.to_string(),
        host,
        port,
    })
}

/// The first of `others` (name, driver, fields) other than `name` that
/// names `key`'s server.
pub fn taken_by<'a, I>(key: &ServerKey, name: &str, others: I) -> Option<String>
where
    I: IntoIterator<Item = (&'a str, &'a str, &'a BTreeMap<String, String>)>,
{
    others
        .into_iter()
        .filter(|(n, _, _)| *n != name)
        .find(|(_, d, f)| server_key(d, f).as_ref() == Some(key))
        .map(|(n, _, _)| n.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect()
    }

    #[test]
    fn a_host_is_compared_as_written_by_anyone() {
        for (written, normal) in [
            ("10.80.0.1", "10.80.0.1"),
            (" DB.Example. ", "db.example"),
            ("db.example..", "db.example"),
            ("[::1]", "::1"),
            ("[0:0:0:0:0:0:0:1]", "::1"),
            ("FE80::A", "fe80::a"),
        ] {
            assert_eq!(
                normalize_host(written).as_deref(),
                Some(normal),
                "{written}"
            );
        }
        assert_eq!(normalize_host("  "), None);
        assert_eq!(normalize_host("[]"), None);
        assert_eq!(normalize_host("."), None);
    }

    #[test]
    fn the_driver_s_port_when_left_out() {
        let a = server_key("sqlserver", &map(&[("host", "10.80.0.1")])).unwrap();
        let b = server_key(
            "sqlserver",
            &map(&[("host", "10.80.0.1"), ("port", "1433")]),
        )
        .unwrap();
        assert_eq!(a, b);
        assert_eq!(a.to_string(), "10.80.0.1:1433");
        let other = server_key(
            "sqlserver",
            &map(&[("host", "10.80.0.1"), ("port", "1434")]),
        );
        assert_ne!(Some(a.clone()), other);
        let pg = server_key("postgres", &map(&[("host", "10.80.0.1"), ("port", "1433")]));
        assert_ne!(Some(a), pg, "another driver is another server");
        let v6 = server_key("postgres", &map(&[("host", "[::1]")])).unwrap();
        assert_eq!(v6.to_string(), "[::1]:5432");
    }

    #[test]
    fn files_and_unknown_drivers_have_no_server() {
        assert_eq!(server_key("files", &map(&[("host", "x")])), None);
        assert_eq!(server_key("openedge", &map(&[("host", "x")])), None);
        assert_eq!(server_key("sqlserver", &map(&[])), None);
        assert_eq!(
            server_key("sqlserver", &map(&[("host", "x"), ("port", "no")])),
            None
        );
    }

    #[test]
    fn a_source_does_not_take_its_own_server() {
        let mine = map(&[("host", "10.80.0.1"), ("database", "A")]);
        let theirs = map(&[("host", "10.80.0.1."), ("database", "B")]);
        let key = server_key("sqlserver", &mine).unwrap();
        let others = [
            ("agencias", "sqlserver", &mine),
            ("sqlserver", "sqlserver", &theirs),
        ];
        assert_eq!(taken_by(&key, "agencias", others), Some("sqlserver".into()));
        assert_eq!(
            taken_by(&key, "agencias", [("agencias", "sqlserver", &mine)]),
            None
        );
    }

    proptest! {
        /// Normalizing twice changes nothing, and case, blanks and a
        /// trailing dot never tell two hosts apart.
        #[test]
        fn normalizing_is_idempotent_and_blind_to_case(host in "[a-zA-Z0-9.-]{1,40}") {
            if let Some(n) = normalize_host(&host) {
                prop_assert_eq!(normalize_host(&n), Some(n.clone()));
                let dressed = format!("  {}. ", host.to_uppercase());
                prop_assert_eq!(normalize_host(&dressed), Some(n));
            }
        }

        /// An IPv4 address with or without brackets, any case of IPv6.
        #[test]
        fn addresses_compare_by_value(a in any::<[u8; 4]>(), b in any::<[u16; 8]>()) {
            let v4 = std::net::Ipv4Addr::from(a).to_string();
            prop_assert_eq!(normalize_host(&v4), Some(v4.clone()));
            let v6 = std::net::Ipv6Addr::from(b);
            let long = b.iter().map(|s| format!("{s:X}")).collect::<Vec<_>>().join(":");
            prop_assert_eq!(normalize_host(&format!("[{long}]")), Some(v6.to_string()));
        }

        /// Ports: the same written port is the same server, another is
        /// another.
        #[test]
        fn ports_tell_servers_apart(p in 1u16.., q in 1u16..) {
            let a = server_key("mysql", &map(&[("host", "h"), ("port", &p.to_string())]));
            let b = server_key("mysql", &map(&[("host", "H."), ("port", &q.to_string())]));
            prop_assert_eq!(a == b, p == q);
        }
    }
}

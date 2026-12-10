//! The installation's revoked certificates, as a metrics port checks a
//! client's (sdk decision 0034, third amendment of 2026-12-10). The node
//! agent keeps two files beside the machine's certificate (core
//! `node-agent/src/revoked.rs`), which every module's copy carries:
//!
//! - `revoked-serials`: a comment line, then one serial per line, lowercase
//!   hex of whole bytes with no leading zero byte;
//! - `revoked-before`: a comment line, then `<role> <machine> <unix
//!   seconds>` per line: a certificate `O=qd, OU=<role>, CN=<machine>` that
//!   starts earlier is revoked (a machine signed again on the spot: a
//!   restored master's machine and agent, whose earlier certificates the
//!   restored core may never have known).
//!
//! A client certificate either names is refused once the TLS handshake
//! passed (the CA's check). A file that is not there names nothing (a core
//! older than the list; the port stays as it was); one that does not read
//! names nothing either and is logged. Read again at every connection: two
//! small files.

use std::path::Path;

use x509_parser::prelude::{FromDer, X509Certificate};

/// The serials' file.
pub const SERIALS: &str = "revoked-serials";
/// The machines' moments' file.
pub const BEFORE: &str = "revoked-before";

/// What a client certificate is, for the lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Presented {
    /// Lowercase hex of whole bytes, no leading zero byte.
    pub serial: String,
    /// The subject's unit (the machine's role).
    pub role: String,
    /// The subject's common name (the machine's name).
    pub machine: String,
    /// notBefore, Unix seconds.
    pub not_before: i64,
}

/// A certificate (DER) read for the lists; `None` when it does not parse.
pub fn presented(der: &[u8]) -> Option<Presented> {
    let (_, cert) = X509Certificate::from_der(der).ok()?;
    let first = |it: &mut dyn Iterator<Item = &x509_parser::x509::AttributeTypeAndValue<'_>>| {
        it.next()
            .and_then(|a| a.as_str().ok())
            .unwrap_or_default()
            .to_string()
    };
    let subject = cert.subject();
    let role = first(&mut subject.iter_organizational_unit());
    let machine = first(&mut subject.iter_common_name());
    let presented = Presented {
        serial: normal(&hex(cert.raw_serial()))?,
        role,
        machine,
        not_before: cert.validity().not_before.timestamp(),
    };
    Some(presented)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A serial normalised: lowercase hex of whole bytes, no leading zero byte.
pub fn normal(text: &str) -> Option<String> {
    let digits: String = text
        .trim()
        .chars()
        .filter(|c| *c != ':')
        .collect::<String>()
        .to_ascii_lowercase();
    if digits.is_empty() || digits.len() > 128 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let padded = if digits.len() % 2 == 1 {
        format!("0{digits}")
    } else {
        digits
    };
    let mut s = padded.as_str();
    while s.len() > 2 && s.starts_with("00") {
        s = &s[2..];
    }
    (s != "00").then(|| s.to_string())
}

/// Why `cert` must not pass with the lists in `dir`; `None` when it may.
pub fn refused(dir: &Path, cert: &Presented) -> Option<&'static str> {
    if let Some(text) = read(&dir.join(SERIALS)) {
        let listed = text
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .any(|l| normal(l).as_deref() == Some(cert.serial.as_str()));
        if listed {
            return Some("revoked");
        }
    }
    if let Some(text) = read(&dir.join(BEFORE)) {
        for line in text.lines().map(str::trim) {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut parts = line.split_whitespace();
            let (Some(role), Some(machine), Some(before), None) =
                (parts.next(), parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            let Ok(before) = before.parse::<i64>() else {
                continue;
            };
            if role == cert.role && machine == cert.machine && cert.not_before < before {
                return Some("signed before its machine was signed again");
            }
        }
    }
    None
}

fn read(file: &Path) -> Option<String> {
    match std::fs::read_to_string(file) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => {
            tracing::warn!(file = %file.display(), error = %e, "the revoked certificates' list does not read");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cert(serial: &str, role: &str, machine: &str, not_before: i64) -> Presented {
        Presented {
            serial: serial.into(),
            role: role.into(),
            machine: machine.into(),
            not_before,
        }
    }

    #[test]
    fn a_listed_serial_or_an_earlier_certificate_of_a_machine_signed_again_is_refused() {
        let dir = std::env::temp_dir().join(format!("qd-port-revoked-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let kit = cert("ab12", "updater", "updater", 100);
        assert_eq!(refused(&dir, &kit), None, "no list: as before");
        std::fs::write(dir.join(SERIALS), "# list\nAB:12\n").unwrap();
        assert_eq!(refused(&dir, &kit), Some("revoked"));
        std::fs::write(dir.join(SERIALS), "# none\n").unwrap();
        std::fs::write(
            dir.join(BEFORE),
            "# moments\nupdater updater 200\nnot a line\napp qd-master 50\n",
        )
        .unwrap();
        assert!(refused(&dir, &kit).is_some(), "it starts before 200");
        assert_eq!(
            refused(&dir, &cert("cd", "updater", "updater", 200)),
            None,
            "the new one"
        );
        assert_eq!(
            refused(&dir, &cert("cd", "updater", "updater", 900)),
            None,
            "a renewal"
        );
        assert_eq!(
            refused(&dir, &cert("cd", "lake", "updater", 100)),
            None,
            "another role"
        );
        assert!(refused(&dir, &cert("cd", "app", "qd-master", 49)).is_some());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn serials_compare_as_the_core_keeps_them() {
        assert_eq!(normal("00:AB").as_deref(), Some("ab"));
        assert_eq!(normal("0abc").as_deref(), Some("0abc"));
        assert_eq!(normal("00"), None);
        assert_eq!(hex(&[0x00, 0xab]), "00ab");
    }
}

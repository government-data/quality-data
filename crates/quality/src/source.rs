//! Sources (decision 0036): a source is a connection of a driver. The
//! drivers are a catalog: each says its fields, which of them are secret,
//! and the engine that reads it (decision 0090: Trino, through its
//! connector). Pure: the store seals the secrets, the engine connects. A saved source of a driver not
//! in the catalog (OpenEdge's, decision 0077) stays saved, and is
//! neither listed nor read.

use std::collections::BTreeMap;

/// The engine that reads a driver's sources. Trino is the one today
/// (decision 0090, ruling 115); another engine is another variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Engine {
    /// Trino, through the connector its extraction names.
    Trino,
}

/// What a field holds, and so how it is kept and shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldKind {
    Text,
    Port,
    /// `true` or `false`; left out, `false`.
    Flag,
    /// Kept only sealed, in two versions; never sent back to a browser.
    Secret,
    /// A PEM certificate (several lines, at most 16 KiB).
    Pem,
}

/// One field of a driver's form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Field {
    pub key: &'static str,
    pub kind: FieldKind,
    pub required: bool,
}

/// A driver of the catalog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Driver {
    pub id: &'static str,
    pub engine: Engine,
    pub default_port: Option<u16>,
    pub fields: &'static [Field],
}

const fn field(key: &'static str, kind: FieldKind, required: bool) -> Field {
    Field {
        key,
        kind,
        required,
    }
}

const HOST: Field = field("host", FieldKind::Text, true);
const PORT: Field = field("port", FieldKind::Port, false);
const DATABASE: Field = field("database", FieldKind::Text, true);
const USER: Field = field("user", FieldKind::Secret, true);
const PASSWORD: Field = field("password", FieldKind::Secret, true);
const OPTIONS: Field = field("options", FieldKind::Text, false);

/// Server, port, database, user, password and the driver's options.
const SERVER: &[Field] = &[HOST, PORT, DATABASE, USER, PASSWORD, OPTIONS];

/// SQL Server's: [`SERVER`] and whether its certificate is accepted
/// without being verified (off unless set: a self-signed server).
const SQLSERVER_FIELDS: &[Field] = &[
    HOST,
    PORT,
    DATABASE,
    USER,
    PASSWORD,
    OPTIONS,
    field("trust_server_certificate", FieldKind::Flag, false),
];

/// PostgreSQL's entry.
pub const POSTGRES: Driver = Driver {
    id: "postgres",
    engine: Engine::Trino,
    default_port: Some(5432),
    fields: SERVER,
};

/// MySQL's entry.
pub const MYSQL: Driver = Driver {
    id: "mysql",
    engine: Engine::Trino,
    default_port: Some(3306),
    fields: SERVER,
};

/// SQL Server's entry.
pub const SQLSERVER: Driver = Driver {
    id: "sqlserver",
    engine: Engine::Trino,
    default_port: Some(1433),
    fields: SQLSERVER_FIELDS,
};

/// Oracle's entry.
pub const ORACLE: Driver = Driver {
    id: "oracle",
    engine: Engine::Trino,
    default_port: Some(1521),
    fields: &[
        HOST,
        PORT,
        field("service", FieldKind::Text, true),
        USER,
        PASSWORD,
        OPTIONS,
        // The Oracle schema whose tables it reads; left out, the
        // connected user (decision 0077 point 8).
        field("owner", FieldKind::Text, false),
    ],
};

/// Files (decision 0114, point 1, as amended on 2026-12-22): what it says
/// of itself and where its raw files are
/// ([`quality_files::location::Location`]): quality's landing (left out),
/// a data bucket of the lake, or an S3-compatible store with its access
/// key (secret). `retention_days` is taken and ignored: quality never
/// deletes raw files by age (the user's ruling of 2026-12-22; a bucket's
/// lifecycle does).
pub const FILES: Driver = Driver {
    id: "files",
    engine: Engine::Trino,
    default_port: None,
    fields: &[
        field("description", FieldKind::Text, false),
        field("retention_days", FieldKind::Port, false),
        field("location", FieldKind::Text, false),
        field("bucket", FieldKind::Text, false),
        field("prefix", FieldKind::Text, false),
        field("endpoint", FieldKind::Text, false),
        field("region", FieldKind::Text, false),
        field("ca", FieldKind::Pem, false),
        field("access_key", FieldKind::Secret, false),
        field("secret_key", FieldKind::Secret, false),
    ],
};

/// The drivers there are: the data half of each source kind
/// ([`crate::source_kind`]). A new engine is a new entry and its adapter.
pub const DRIVERS: &[Driver] = &[POSTGRES, MYSQL, SQLSERVER, ORACLE, FILES];

/// The driver `id`, if there is one.
pub fn driver(id: &str) -> Option<&'static Driver> {
    DRIVERS.iter().find(|d| d.id == id)
}

/// A source as an administrator writes it: the fields that are not secret
/// in `fields`, the secret ones in `secrets`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    pub name: String,
    pub driver: String,
    pub fields: BTreeMap<String, String>,
    pub secrets: BTreeMap<String, String>,
}

/// Why a source is refused; the field it is about, by key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceError {
    /// Not 1–63 of `a-z`, `0-9`, `_`, starting with a letter.
    Name,
    UnknownDriver,
    UnknownField(String),
    /// A secret field written in the clear, or a clear one as a secret.
    WrongPlace(String),
    Missing(String),
    Port(String),
    /// Empty, longer than [`MAX_VALUE`], or with control characters.
    Value(String),
}

/// The longest value a field may have.
pub const MAX_VALUE: usize = 1_000;

/// A source's name: what a mapping calls it.
pub fn valid_name(name: &str) -> bool {
    let b = name.as_bytes();
    (1..=63).contains(&b.len())
        && b[0].is_ascii_lowercase()
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_')
}

impl Source {
    /// Its driver, if the source holds together; every reason otherwise.
    pub fn validate(&self) -> Result<&'static Driver, Vec<SourceError>> {
        let mut errors = Vec::new();
        if !valid_name(&self.name) {
            errors.push(SourceError::Name);
        }
        let Some(driver) = driver(&self.driver) else {
            errors.push(SourceError::UnknownDriver);
            return Err(errors);
        };
        for (place, values) in [(false, &self.fields), (true, &self.secrets)] {
            for (key, value) in values {
                let Some(f) = driver.fields.iter().find(|f| f.key == key) else {
                    errors.push(SourceError::UnknownField(key.clone()));
                    continue;
                };
                if (f.kind == FieldKind::Secret) != place {
                    errors.push(SourceError::WrongPlace(key.clone()));
                } else if f.kind == FieldKind::Pem {
                    if !quality_files::location::valid_ca(value) {
                        errors.push(SourceError::Value(key.clone()));
                    }
                } else if value.trim().is_empty()
                    || value.chars().count() > MAX_VALUE
                    || value.chars().any(char::is_control)
                {
                    errors.push(SourceError::Value(key.clone()));
                } else if f.kind == FieldKind::Port && !value.parse::<u16>().is_ok_and(|p| p > 0) {
                    errors.push(SourceError::Port(key.clone()));
                } else if f.kind == FieldKind::Flag && !matches!(value.as_str(), "true" | "false") {
                    errors.push(SourceError::Value(key.clone()));
                }
            }
        }
        for f in driver.fields.iter().filter(|f| f.required) {
            let values = if f.kind == FieldKind::Secret {
                &self.secrets
            } else {
                &self.fields
            };
            if !values.contains_key(f.key) {
                errors.push(SourceError::Missing(f.key.to_string()));
            }
        }
        if driver.id == FILES.id && errors.is_empty() {
            if let Err(e) = self.location() {
                errors.extend(e.iter().map(|e| match e {
                    quality_files::location::LocationError::Missing(f) => {
                        SourceError::Missing((*f).to_string())
                    }
                    other => SourceError::Value(other.field().to_string()),
                }));
            }
        }
        if errors.is_empty() {
            Ok(driver)
        } else {
            Err(errors)
        }
    }

    /// Where a files source's raw files are (its fields, and which secret
    /// keys it has).
    pub fn location(
        &self,
    ) -> Result<quality_files::location::Location, Vec<quality_files::location::LocationError>>
    {
        let secrets: Vec<&str> = self.secrets.keys().map(String::as_str).collect();
        quality_files::location::Location::of(&self.fields, &secrets)
    }

    /// Leaves out the secrets kept from before that its fields no longer
    /// use: a files source's access key once it is not on an
    /// S3-compatible store.
    pub fn drop_unused_secrets(&mut self) {
        if self.driver == FILES.id && self.fields.get("location").map(String::as_str) != Some("s3")
        {
            self.secrets
                .retain(|k, _| k != "access_key" && k != "secret_key");
        }
    }

    /// Whether the flag `key` is set; left out, it is not.
    pub fn flag(&self, key: &str) -> bool {
        flag(&self.fields, key)
    }

    /// The port it connects to: its own, or the driver's.
    pub fn port(&self) -> Option<u16> {
        self.fields
            .get("port")
            .and_then(|p| p.parse().ok())
            .or_else(|| driver(&self.driver).and_then(|d| d.default_port))
    }
}

/// Whether the flag `key` is set in a source's `fields`; left out, it is
/// not.
pub fn flag(fields: &BTreeMap<String, String>, key: &str) -> bool {
    fields.get(key).is_some_and(|v| v == "true")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    fn postgres() -> Source {
        Source {
            name: "core".into(),
            driver: "postgres".into(),
            fields: map(&[("host", "db.example"), ("database", "core")]),
            secrets: map(&[("user", "reader"), ("password", "synthetic")]),
        }
    }

    #[test]
    fn every_driver_says_its_engine_and_keeps_its_credentials_secret() {
        for d in DRIVERS.iter().filter(|d| d.id != "files") {
            for key in ["user", "password"] {
                let f = d.fields.iter().find(|f| f.key == key).unwrap();
                assert_eq!(f.kind, FieldKind::Secret, "{} {key}", d.id);
            }
        }
        // Read by Trino's connectors (decision 0090).
        for id in ["postgres", "mysql", "sqlserver", "oracle"] {
            assert_eq!(driver(id).unwrap().engine, Engine::Trino, "{id}");
        }
        assert!(driver("excel").is_none());
        // Files: secrets only for an S3-compatible store's keys (decision
        // 0114, amendment of 2026-12-22).
        let files = driver("files").unwrap();
        let secret: Vec<&str> = files
            .fields
            .iter()
            .filter(|f| f.kind == FieldKind::Secret)
            .map(|f| f.key)
            .collect();
        assert_eq!(secret, ["access_key", "secret_key"]);
        assert_eq!(files.default_port, None);
        // OpenEdge: no driver any more (decision 0077, Open 1).
        assert!(driver("openedge").is_none());
    }

    #[test]
    fn a_source_holds_together_with_its_drivers_fields() {
        let s = postgres();
        assert_eq!(s.validate().unwrap().id, "postgres");
        assert_eq!(s.port(), Some(5432));
        let mut own = s.clone();
        own.fields.insert("port".into(), "6432".into());
        assert_eq!(own.port(), Some(6432));
        // Oracle names a service, not a database.
        let mut oracle = s.clone();
        oracle.driver = "oracle".into();
        assert_eq!(
            oracle.validate().unwrap_err(),
            [
                SourceError::UnknownField("database".into()),
                SourceError::Missing("service".into())
            ]
        );
    }

    #[test]
    fn an_oracle_owner_and_a_trusted_certificate_are_optional() {
        let mut oracle = postgres();
        oracle.driver = "oracle".into();
        oracle.fields = map(&[("host", "db.example"), ("service", "FREEPDB1")]);
        assert_eq!(oracle.validate().unwrap().id, "oracle");
        oracle.fields.insert("owner".into(), "QS_APP".into());
        assert_eq!(oracle.validate().unwrap().id, "oracle");
        let mut sql = postgres();
        sql.driver = "sqlserver".into();
        assert!(!sql.flag("trust_server_certificate"), "off unless set");
        for (value, valid) in [("true", true), ("false", true), ("yes", false)] {
            sql.fields
                .insert("trust_server_certificate".into(), value.into());
            assert_eq!(sql.validate().is_ok(), valid, "{value}");
        }
        sql.fields
            .insert("trust_server_certificate".into(), "true".into());
        assert!(sql.flag("trust_server_certificate"));
        // Each driver's own: Postgres has neither.
        let mut pg = postgres();
        pg.fields.insert("owner".into(), "HR".into());
        pg.fields
            .insert("trust_server_certificate".into(), "true".into());
        assert_eq!(
            pg.validate().unwrap_err(),
            [
                SourceError::UnknownField("owner".into()),
                SourceError::UnknownField("trust_server_certificate".into())
            ]
        );
    }

    #[test]
    fn a_source_that_does_not_hold_together_says_every_reason() {
        let mut s = postgres();
        s.name = "Core-1".into();
        s.fields.insert("password".into(), "in the clear".into());
        s.fields.insert("port".into(), "70000".into());
        s.fields.insert("options".into(), "a\nb".into());
        s.secrets.remove("user");
        assert_eq!(
            s.validate().unwrap_err(),
            [
                SourceError::Name,
                SourceError::Value("options".into()),
                SourceError::WrongPlace("password".into()),
                SourceError::Port("port".into()),
                SourceError::Missing("user".into()),
            ]
        );
        s.driver = "excel".into();
        assert_eq!(
            s.validate().unwrap_err(),
            [SourceError::Name, SourceError::UnknownDriver]
        );
    }

    #[test]
    fn a_files_source_says_where_its_files_are() {
        let files = |fields: &[(&str, &str)], secrets: &[(&str, &str)]| Source {
            name: "entregas".into(),
            driver: "files".into(),
            fields: map(fields),
            secrets: map(secrets),
        };
        // Today's sources: the landing, retention taken and ignored.
        assert!(files(&[("retention_days", "90")], &[]).validate().is_ok());
        let lake = files(
            &[("location", "lake"), ("bucket", "files"), ("prefix", "p")],
            &[],
        );
        assert!(lake.validate().is_ok());
        let internal = files(&[("location", "lake"), ("bucket", "qd-lake")], &[]);
        assert_eq!(
            internal.validate().unwrap_err(),
            [SourceError::Value("bucket".into())]
        );
        let s3 = files(
            &[
                ("location", "s3"),
                ("endpoint", "https://s3.example"),
                ("bucket", "entregas"),
                (
                    "ca",
                    "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n",
                ),
            ],
            &[("access_key", "AK"), ("secret_key", "synthetic")],
        );
        assert!(s3.validate().is_ok(), "{:?}", s3.validate());
        let mut no_keys = s3.clone();
        no_keys.secrets.clear();
        assert_eq!(
            no_keys.validate().unwrap_err(),
            [
                SourceError::Missing("access_key".into()),
                SourceError::Missing("secret_key".into())
            ]
        );
    }

    #[test]
    fn a_name_is_what_a_mapping_can_call_it() {
        assert!(valid_name("core_2"));
        for bad in ["", "2core", "Core", "core-2", &"a".repeat(64)] {
            assert!(!valid_name(bad), "{bad}");
        }
    }
}

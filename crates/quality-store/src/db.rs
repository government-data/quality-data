//! Postgres integration: an env-configured connection pool. The module's
//! schema is its migrations ([`crate::module_migrations`]); the pool is
//! injected by the composition root.

use std::fmt;
use std::str::FromStr;
use std::time::Duration;

pub use sqlx::postgres::PgPool;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions, PgSslMode};

/// Connection-pool configuration, sourced entirely from the environment.
#[derive(Debug, Clone)]
pub struct PgConfig {
    /// Where and as whom to connect.
    pub options: PgConnectOptions,
    /// Upper bound on the number of pooled connections.
    pub max_connections: u32,
    /// Connections kept open even while idle.
    pub min_connections: u32,
    /// How long `acquire` waits for a free connection before erroring.
    pub acquire_timeout: Duration,
}

impl PgConfig {
    /// Read pool configuration from the environment.
    ///
    /// Installed as a module, the update agent's variables (quality-sdk
    /// decision 0012), as every module reads them: `QD_DB_HOST`,
    /// `QD_DB_PORT` (5432), `QD_DB_USER`, `QD_DB_NAME`, the password in
    /// `QD_DB_PASSWORD_FILE` (`/run/secrets/database-password`),
    /// `QD_DB_CA_FILE` and `QD_DB_SSLMODE` (`verify-full`). Without
    /// `QD_DB_HOST` (development, tests):
    ///
    /// - `DATABASE_URL` — connection string (required). May instead be supplied
    ///   as a file via `DATABASE_URL_FILE` (the Docker-secrets convention, where
    ///   a secret is mounted under `/run/secrets`); the direct variable wins when
    ///   both are set, and a trailing newline in the file is trimmed.
    /// - `DATABASE_MAX_CONNECTIONS` — pool ceiling (default `10`)
    /// - `DATABASE_MIN_CONNECTIONS` — warm minimum (default `0`)
    /// - `DATABASE_ACQUIRE_TIMEOUT_SECS` — acquire timeout in seconds (default `30`)
    pub fn from_env() -> Result<Self, PgConfigError> {
        let options = match std::env::var("QD_DB_HOST")
            .ok()
            .filter(|h| !h.trim().is_empty())
        {
            Some(host) => module_options(&host)?,
            None => {
                let url = resolve_secret(
                    "DATABASE_URL",
                    std::env::var("DATABASE_URL").ok(),
                    std::env::var("DATABASE_URL_FILE").ok(),
                )?
                .filter(|u| !u.trim().is_empty())
                .ok_or(PgConfigError::MissingUrl)?;
                url.parse().map_err(|_| PgConfigError::InvalidValue {
                    key: "DATABASE_URL".into(),
                    value: "(not shown)".into(),
                })?
            }
        };

        let max_connections = parse_env("DATABASE_MAX_CONNECTIONS", 10)?;
        let min_connections = parse_env("DATABASE_MIN_CONNECTIONS", 0)?;
        let acquire_secs = parse_env::<u64>("DATABASE_ACQUIRE_TIMEOUT_SECS", 30)?;

        Ok(Self {
            options,
            max_connections,
            min_connections,
            acquire_timeout: Duration::from_secs(acquire_secs),
        })
    }
}

/// The module's database as the update agent provisioned it.
fn module_options(host: &str) -> Result<PgConnectOptions, PgConfigError> {
    let var = |key: &str| {
        std::env::var(key)
            .ok()
            .filter(|v| !v.trim().is_empty())
            .ok_or_else(|| PgConfigError::Missing(key.to_string()))
    };
    let port = parse_env::<u16>("QD_DB_PORT", 5432)?;
    let password_file = std::env::var("QD_DB_PASSWORD_FILE")
        .unwrap_or_else(|_| "/run/secrets/database-password".to_string());
    let password = resolve_secret("QD_DB_PASSWORD", None, Some(password_file))?
        .ok_or_else(|| PgConfigError::Missing("QD_DB_PASSWORD_FILE".into()))?;
    let mode = std::env::var("QD_DB_SSLMODE").unwrap_or_else(|_| "verify-full".into());
    let ssl = match mode.as_str() {
        "verify-full" => PgSslMode::VerifyFull,
        "verify-ca" => PgSslMode::VerifyCa,
        "require" => PgSslMode::Require,
        "disable" => PgSslMode::Disable,
        _ => {
            return Err(PgConfigError::InvalidValue {
                key: "QD_DB_SSLMODE".into(),
                value: mode,
            })
        }
    };
    let options = PgConnectOptions::new()
        .host(host)
        .port(port)
        .username(&var("QD_DB_USER")?)
        .database(&var("QD_DB_NAME")?)
        .password(&password)
        .ssl_mode(ssl);
    Ok(
        match std::env::var("QD_DB_CA_FILE")
            .ok()
            .filter(|v| !v.is_empty())
        {
            Some(ca) => options.ssl_root_cert(ca),
            None => options,
        },
    )
}

/// Resolve a secret from a direct value or a `*_FILE` indirection.
///
/// `direct` (the `NAME` variable) takes precedence; otherwise the value is read
/// from the file at `file` (the `NAME_FILE` variable), which is how a Docker
/// secret — mounted as a file under `/run/secrets` — is consumed. A trailing
/// newline (as most secret files carry) is trimmed. Returns `None` when neither
/// is provided; a `NAME_FILE` that cannot be read is a hard error, since a
/// misconfigured secret should fail fast, not fall through to "missing".
///
/// Kept as a pure function (values passed in, not read from the environment) so
/// it is testable without mutating process-global state.
fn resolve_secret(
    name: &str,
    direct: Option<String>,
    file: Option<String>,
) -> Result<Option<String>, PgConfigError> {
    if let Some(value) = direct.filter(|v| !v.trim().is_empty()) {
        return Ok(Some(value));
    }
    if let Some(path) = file.filter(|p| !p.trim().is_empty()) {
        let contents =
            std::fs::read_to_string(&path).map_err(|e| PgConfigError::UnreadableSecretFile {
                key: format!("{name}_FILE"),
                path,
                error: e.to_string(),
            })?;
        return Ok(Some(contents.trim_end_matches(['\n', '\r']).to_string()));
    }
    Ok(None)
}

/// Parse an optional environment variable, falling back to `default` when unset.
///
/// A present-but-unparseable value is an error rather than a silent fallback, so
/// a typo in `DATABASE_MAX_CONNECTIONS` fails fast at startup.
fn parse_env<T>(key: &str, default: T) -> Result<T, PgConfigError>
where
    T: FromStr,
{
    match std::env::var(key) {
        Ok(raw) => raw.parse().map_err(|_| PgConfigError::InvalidValue {
            key: key.to_string(),
            value: raw,
        }),
        Err(_) => Ok(default),
    }
}

/// Build and eagerly connect a Postgres pool from configuration.
///
/// The pool opens a connection immediately, so a misconfigured or unreachable
/// database is caught here at startup rather than on the first request.
pub async fn connect(config: &PgConfig) -> Result<PgPool, sqlx::Error> {
    PgPoolOptions::new()
        .max_connections(config.max_connections)
        .min_connections(config.min_connections)
        .acquire_timeout(config.acquire_timeout)
        .connect_with(config.options.clone())
        .await
}

/// A malformed or missing database environment value.
#[derive(Debug)]
pub enum PgConfigError {
    /// Neither `DATABASE_URL` nor `DATABASE_URL_FILE` yielded a non-empty value.
    MissingUrl,
    /// A variable of the module's database the agent writes.
    Missing(String),
    /// A numeric setting was present but could not be parsed.
    InvalidValue { key: String, value: String },
    /// A `*_FILE` secret indirection pointed at a file that could not be read.
    UnreadableSecretFile {
        key: String,
        path: String,
        error: String,
    },
}

impl fmt::Display for PgConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingUrl => write!(
                f,
                "DATABASE_URL is required and must be non-empty (or provide DATABASE_URL_FILE)"
            ),
            Self::Missing(key) => write!(f, "{key} is required"),
            Self::InvalidValue { key, value } => write!(f, "invalid {key}: {value:?}"),
            Self::UnreadableSecretFile { key, path, error } => {
                write!(
                    f,
                    "{key} points at {path:?} which could not be read: {error}"
                )
            }
        }
    }
}

impl std::error::Error for PgConfigError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_secret_prefers_the_direct_value() {
        let out = resolve_secret(
            "DATABASE_URL",
            Some("postgres://direct".to_string()),
            Some("/does/not/matter".to_string()),
        )
        .unwrap();
        assert_eq!(out.as_deref(), Some("postgres://direct"));
    }

    #[test]
    fn resolve_secret_reads_the_file_and_trims_newline() {
        let dir = std::env::temp_dir();
        let path = dir.join(format!("authapp-secret-{}.txt", std::process::id()));
        std::fs::write(&path, "postgres://from-file\n").unwrap();

        let out = resolve_secret(
            "DATABASE_URL",
            None,
            Some(path.to_string_lossy().into_owned()),
        )
        .unwrap();
        assert_eq!(out.as_deref(), Some("postgres://from-file"));

        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn resolve_secret_is_none_when_neither_is_provided() {
        assert!(resolve_secret("DATABASE_URL", None, None)
            .unwrap()
            .is_none());
        // An empty direct value falls through to "none", not to an empty URL.
        assert!(resolve_secret("DATABASE_URL", Some("  ".to_string()), None)
            .unwrap()
            .is_none());
    }

    #[test]
    fn resolve_secret_errors_when_the_file_is_unreadable() {
        let err = resolve_secret(
            "DATABASE_URL",
            None,
            Some("/no/such/secret/file".to_string()),
        )
        .unwrap_err();
        assert!(matches!(err, PgConfigError::UnreadableSecretFile { .. }));
    }
}

//! quality-store — the quality module's own storage: its PostgreSQL pool
//! and migrations, the sealing of its secrets, and the versioned catalog on
//! Dolt (decision 0021). The module owns these; it shares no database and
//! no code with the core (decision 0107).

pub mod catalog_dolt;
pub mod db;
pub mod module_migrations;
pub mod secret_box;

pub use db::{connect, PgConfig, PgConfigError, PgPool};
pub use secret_box::{KeySource, SecretBox};

/// A value from `name`, or from the file `name_FILE` names (a Compose
/// secret), trimmed; `None` when neither is set or the value is empty.
pub fn key_from_env(name: &str) -> Result<Option<String>, String> {
    if let Some(value) = std::env::var(name).ok().filter(|v| !v.trim().is_empty()) {
        return Ok(Some(value));
    }
    let file_var = format!("{name}_FILE");
    match std::env::var(&file_var)
        .ok()
        .filter(|p| !p.trim().is_empty())
    {
        None => Ok(None),
        Some(path) => std::fs::read_to_string(&path)
            .map(|k| Some(k.trim().to_string()).filter(|k| !k.is_empty()))
            .map_err(|e| format!("{file_var} {path}: {e}")),
    }
}

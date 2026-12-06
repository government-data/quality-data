//! The module's database pool: its own database (`data.databases` in its
//! manifest), never the core's.

use quality_store::{PgConfig, PgPool};

/// The pool.
pub(crate) struct Database {
    pub(crate) pool: PgPool,
}

/// Connect eagerly, so a bad DSN or a down database fails now; the schema
/// is the module's migrations ([`crate::modules::migrate`]).
pub(crate) async fn connect(pg_config: &PgConfig) -> Result<Database, Box<dyn std::error::Error>> {
    let pool = quality_store::connect(pg_config).await?;
    Ok(Database { pool })
}

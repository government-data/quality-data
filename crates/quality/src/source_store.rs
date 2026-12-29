//! The sources' store (decision 0036), the module's own adapter as the queue
//! is. The secret fields are sealed
//! by a [`Sealer`] as one JSON object, in two versions: writing a secret
//! moves the current version to the previous one; a secret left out of an
//! edit keeps its value. What is read back for people never has a secret,
//! only which ones are set.

use std::collections::BTreeMap;

use serde::Serialize;
use sqlx::PgPool;

use crate::source::{Source, SourceError};

/// Seals and opens secrets (the installation's key, `secret_box`).
pub trait Sealer: Send + Sync {
    fn seal(&self, plain: &str) -> Result<String, String>;
    fn open(&self, sealed: &str) -> Result<String, String>;
}

/// Why a source was not stored or read.
#[derive(Debug)]
pub enum StoreError {
    /// The source does not hold together: every reason.
    Invalid(Vec<SourceError>),
    /// No source by that name.
    NotFound,
    /// The key could not seal or open its secrets.
    Seal,
    /// Another source already names its server (decision 0108: a source
    /// is a server): that source, and the server as `host:port`.
    ServerTaken {
        source: String,
        server: String,
    },
    Db(sqlx::Error),
}

impl From<sqlx::Error> for StoreError {
    fn from(e: sqlx::Error) -> Self {
        Self::Db(e)
    }
}

/// A source as people see it: its secrets only by name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
pub struct SourceView {
    pub name: String,
    pub driver: String,
    pub fields: BTreeMap<String, String>,
    /// The secret fields that are set.
    pub secrets: Vec<String>,
    /// When the current secrets were written (RFC 3339).
    pub secrets_set_at: String,
    /// Whether a previous version is kept.
    pub previous: bool,
    /// The engine's own name, as its last listing read it (`@@SERVERNAME`
    /// on SQL Server): none before, or for a files source.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,
    /// The other sources, of those the caller may view, that reach the
    /// same engine through another address or port: a warning, never a
    /// refusal.
    pub same_engine_as: Vec<String>,
}

/// A source a configuration release declares and no one has saved yet
/// (quality-sdk decision 0025): what an administrator's form starts from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
pub struct DeclaredView {
    pub name: String,
    pub driver: String,
    pub fields: BTreeMap<String, String>,
    /// The release that last declared it.
    pub version: String,
}

/// The declared sources that are not saved, by name.
pub async fn declared(pool: &PgPool) -> Result<Vec<DeclaredView>, sqlx::Error> {
    let rows: Vec<(String, String, serde_json::Value, String)> = sqlx::query_as(
        "SELECT d.name, d.driver, d.fields, d.version FROM quality.declared_sources d
          WHERE NOT EXISTS (SELECT 1 FROM quality.sources s WHERE s.name = d.name)
          ORDER BY d.name",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(name, driver, fields, version)| DeclaredView {
            name,
            driver,
            fields: serde_json::from_value(fields).unwrap_or_default(),
            version,
        })
        .collect())
}

/// A source with its secrets, for one job: the current version, and the
/// previous one if there is one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Credentials {
    pub source: Source,
    pub previous: Option<BTreeMap<String, String>>,
}

type Secrets = BTreeMap<String, String>;

#[derive(sqlx::FromRow)]
struct Row {
    name: String,
    driver: String,
    fields: sqlx::types::Json<BTreeMap<String, String>>,
    secrets: String,
    secrets_set_at: chrono::DateTime<chrono::Utc>,
    previous_secrets: Option<String>,
}

const COLUMNS: &str = "name, driver, fields, secrets, secrets_set_at, previous_secrets";

fn open(sealer: &dyn Sealer, sealed: &str) -> Result<Secrets, StoreError> {
    let plain = sealer.open(sealed).map_err(|_| StoreError::Seal)?;
    serde_json::from_str(&plain).map_err(|_| StoreError::Seal)
}

fn seal(sealer: &dyn Sealer, secrets: &Secrets) -> Result<String, StoreError> {
    let plain = serde_json::to_string(secrets).map_err(|_| StoreError::Seal)?;
    sealer.seal(&plain).map_err(|_| StoreError::Seal)
}

async fn row<'e, E>(db: E, name: &str) -> Result<Option<Row>, sqlx::Error>
where
    E: sqlx::PgExecutor<'e>,
{
    sqlx::query_as(&format!(
        "SELECT {COLUMNS} FROM quality.sources WHERE name = $1"
    ))
    .bind(name)
    .fetch_optional(db)
    .await
}

/// A source's name, driver and fields.
type NamedFields = (String, String, sqlx::types::Json<BTreeMap<String, String>>);

/// Refuses `merged` when another source names its server, on creation or
/// when its server changes: one that already shared it before this rule
/// keeps saving while its server stays. Under the sources' server lock,
/// so two saves at once cannot both take the same server.
async fn server_free(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    merged: &Source,
    current: Option<&Row>,
) -> Result<(), StoreError> {
    use crate::source_server::{server_key, taken_by};
    let Some(key) = server_key(&merged.driver, &merged.fields) else {
        return Ok(());
    };
    if current.is_some_and(|r| server_key(&r.driver, &r.fields.0).as_ref() == Some(&key)) {
        return Ok(());
    }
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('quality.sources.server'))")
        .execute(&mut **tx)
        .await?;
    let others: Vec<NamedFields> = sqlx::query_as(
        "SELECT name, driver, fields FROM quality.sources WHERE name <> $1 \
              ORDER BY created_at, name",
    )
    .bind(&merged.name)
    .fetch_all(&mut **tx)
    .await?;
    let others = others
        .iter()
        .map(|(n, d, f)| (n.as_str(), d.as_str(), &f.0));
    match taken_by(&key, &merged.name, others) {
        Some(source) => Err(StoreError::ServerTaken {
            source,
            server: key.to_string(),
        }),
        None => Ok(()),
    }
}

/// What [`put`] did, for the audit log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Put {
    Created,
    /// Its fields; its secrets as they were.
    Changed,
    /// Its secrets (and maybe its fields): the previous version kept.
    SecretsChanged,
}

/// Creates the source, or replaces its fields; its secrets are those
/// written merged over the current ones. Validated whole, after merging.
pub async fn put(pool: &PgPool, sealer: &dyn Sealer, source: &Source) -> Result<Put, StoreError> {
    let mut tx = pool.begin().await?;
    let held = row(&mut *tx, &source.name).await?;
    let current = match &held {
        Some(r) => Some((open(sealer, &r.secrets)?, r.secrets.clone())),
        None => None,
    };
    let mut merged = source.clone();
    if let Some((secrets, _)) = &current {
        for (key, value) in secrets {
            merged.secrets.entry(key.clone()).or_insert(value.clone());
        }
    }
    merged.drop_unused_secrets();
    let driver = merged.validate().map_err(StoreError::Invalid)?;
    // A driver's secrets only: a field the new driver does not have goes.
    merged
        .secrets
        .retain(|k, _| driver.fields.iter().any(|f| f.key == k));
    server_free(&mut tx, &merged, held.as_ref()).await?;
    let fields = sqlx::types::Json(&merged.fields);
    let put = match current {
        None => {
            sqlx::query(
                "INSERT INTO quality.sources (name, driver, fields, secrets)
                 VALUES ($1, $2, $3, $4)",
            )
            .bind(&merged.name)
            .bind(&merged.driver)
            .bind(fields)
            .bind(seal(sealer, &merged.secrets)?)
            .execute(&mut *tx)
            .await?;
            Put::Created
        }
        Some((secrets, _)) if secrets == merged.secrets => {
            sqlx::query(
                "UPDATE quality.sources SET driver = $2, fields = $3, updated_at = now()
                  WHERE name = $1",
            )
            .bind(&merged.name)
            .bind(&merged.driver)
            .bind(fields)
            .execute(&mut *tx)
            .await?;
            Put::Changed
        }
        Some((_, sealed)) => {
            sqlx::query(
                "UPDATE quality.sources
                    SET driver = $2, fields = $3, secrets = $4, secrets_set_at = now(),
                        previous_secrets = $5, previous_set_at = secrets_set_at,
                        updated_at = now()
                  WHERE name = $1",
            )
            .bind(&merged.name)
            .bind(&merged.driver)
            .bind(fields)
            .bind(seal(sealer, &merged.secrets)?)
            .bind(sealed)
            .execute(&mut *tx)
            .await?;
            Put::SecretsChanged
        }
    };
    // Its engine is asked again by the listing a save queues
    // (`tables_api::list_after_save`): forgotten at once when its server or
    // database may have changed; otherwise one that could not be read is
    // asked again (saving it is how a person says "try again").
    if held
        .as_ref()
        .is_some_and(|r| r.driver != merged.driver || r.fields.0 != merged.fields)
    {
        crate::source_engine_store::forget(&mut *tx, &merged.name).await?;
    } else if held.is_some() {
        crate::source_engine_store::retry(&mut *tx, &merged.name).await?;
    }
    tx.commit().await?;
    Ok(put)
}

fn view(r: Row, sealer: &dyn Sealer) -> Result<SourceView, StoreError> {
    Ok(SourceView {
        secrets: open(sealer, &r.secrets)?.into_keys().collect(),
        name: r.name,
        driver: r.driver,
        fields: r.fields.0,
        secrets_set_at: r
            .secrets_set_at
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        previous: r.previous_secrets.is_some(),
        engine: None,
        same_engine_as: Vec::new(),
    })
}

/// The sources, by name, without their secrets.
pub async fn list(pool: &PgPool, sealer: &dyn Sealer) -> Result<Vec<SourceView>, StoreError> {
    let rows: Vec<Row> = sqlx::query_as(&format!(
        "SELECT {COLUMNS} FROM quality.sources ORDER BY name"
    ))
    .fetch_all(pool)
    .await?;
    let mut engines = crate::source_engine_store::engines(pool).await?;
    rows.into_iter()
        .map(|r| {
            let mut v = view(r, sealer)?;
            if let Some(e) = engines.remove(&v.name) {
                v.engine = Some(e.label);
                v.same_engine_as = e.others;
            }
            Ok(v)
        })
        .collect()
}

/// Whether the source `name` exists.
pub async fn exists(pool: &PgPool, name: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM quality.sources WHERE name = $1)")
        .bind(name)
        .fetch_one(pool)
        .await
}

/// The database the saved source `name` reads (its `database` field);
/// `None` without one or without the source.
pub async fn database_of(pool: &PgPool, name: &str) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar::<_, Option<String>>(
        "SELECT fields->>'database' FROM quality.sources WHERE name = $1",
    )
    .bind(name)
    .fetch_optional(pool)
    .await
    .map(Option::flatten)
}

/// The driver of the source `name`, if there is one.
pub async fn driver_of(pool: &PgPool, name: &str) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT driver FROM quality.sources WHERE name = $1")
        .bind(name)
        .fetch_optional(pool)
        .await
}

/// The source `name`'s row, held: locked for update (`FOR UPDATE`, to
/// delete it) or shared (`FOR SHARE`, while a draft that reads it is
/// approved), until the transaction ends. A deletion and an approval of
/// the same source go one after the other, so `main` never names a source
/// that a deletion took meanwhile. `None` if it is not there.
pub async fn hold(
    pool: &PgPool,
    name: &str,
    to_delete: bool,
) -> Result<Option<sqlx::Transaction<'static, sqlx::Postgres>>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let lock = if to_delete { "FOR UPDATE" } else { "FOR SHARE" };
    let found: Option<i32> = sqlx::query_scalar(&format!(
        "SELECT 1 FROM quality.sources WHERE name = $1 {lock}"
    ))
    .bind(name)
    .fetch_optional(&mut *tx)
    .await?;
    Ok(found.map(|_| tx))
}

/// Deletes the source held for update, and ends the hold.
pub async fn delete_held(
    mut tx: sqlx::Transaction<'static, sqlx::Postgres>,
    name: &str,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query("DELETE FROM quality.sources WHERE name = $1")
        .bind(name)
        .execute(&mut *tx)
        .await?;
    forget_loads(&mut tx, name).await?;
    tx.commit().await?;
    Ok(done.rows_affected() > 0)
}

pub async fn delete(pool: &PgPool, name: &str) -> Result<bool, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let done = sqlx::query("DELETE FROM quality.sources WHERE name = $1")
        .bind(name)
        .execute(&mut *tx)
        .await?;
    forget_loads(&mut tx, name).await?;
    tx.commit().await?;
    Ok(done.rows_affected() > 0)
}

/// What the loads' watch kept of a source (decision 0115): its loads,
/// loads out of range and baselines, gone with it (the bell's notices
/// follow at the next round).
pub const LOAD_ROWS: [&str; 4] = [
    "DELETE FROM quality.load_anomalies WHERE source = $1",
    "DELETE FROM quality.load_observations WHERE source = $1",
    "DELETE FROM quality.load_baselines WHERE source = $1",
    "DELETE FROM quality.load_measure_baselines WHERE source = $1",
];

async fn forget_loads(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    source: &str,
) -> Result<(), sqlx::Error> {
    for sql in LOAD_ROWS {
        sqlx::query(sql).bind(source).execute(&mut **tx).await?;
    }
    Ok(())
}

/// The source `name` with both versions of its secrets, for a job.
pub async fn credentials(
    pool: &PgPool,
    sealer: &dyn Sealer,
    name: &str,
) -> Result<Credentials, StoreError> {
    let r = row(pool, name).await?.ok_or(StoreError::NotFound)?;
    let previous = r
        .previous_secrets
        .as_deref()
        .map(|s| open(sealer, s))
        .transpose()?;
    Ok(Credentials {
        source: Source {
            secrets: open(sealer, &r.secrets)?,
            name: r.name,
            driver: r.driver,
            fields: r.fields.0,
        },
        previous,
    })
}

//! A source's Trino catalog (decision 0090, point 7.5; the ruling of
//! 2026-12-01 on gap A): `src_<source>`, made by a `catalog` job that a job
//! runner runs as `job_catalog`. The core never talks to Trino: it says
//! what the catalog is to be and hands the job over.
//!
//! - **Saved or changed**: the source's listing (`tables`, queued on every
//!   save) runs as a chain whose first step is the `catalog` job, a setup
//!   keyed by the source whose fingerprint is the catalog's properties and
//!   the source's creation: the orchestrator runs it when they changed,
//!   and skips it while they are those it last made.
//! - **Deleted**: a `catalog` job of its own, which only drops it.
//!
//! The job drops the catalog if there and creates it again, so running it
//! twice changes nothing.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::firing::queue_job;
use crate::schedules_api::{Setup, Step};
use crate::source::flag;

/// The job's kind.
pub const KIND: &str = "catalog";

/// What a source's catalog is to be: its driver (which names Trino's
/// connector), its JDBC URL with no secret, and the setup's fingerprint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wanted {
    pub driver: String,
    pub connection_url: String,
    pub fingerprint: String,
}

/// The JDBC URL Trino's connector for `driver` reads the source at, from
/// its fields (never a secret: the user and password go with each
/// statement as extra credentials); `None` for a driver Trino does not
/// read or a source without a host. MySQL's names no database: Trino's
/// connector refuses one in the URL, and lists every database as a schema.
pub fn connection_url(driver: &str, fields: &BTreeMap<String, String>) -> Option<String> {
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

/// The setup's fingerprint: the catalog's properties and the source's
/// creation, so a source deleted and saved again is made again.
pub fn fingerprint(driver: &str, connection_url: &str, created_at: DateTime<Utc>) -> String {
    let text = format!(
        "{driver}\n{connection_url}\n{}",
        created_at.timestamp_micros()
    );
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

/// A source's driver, fields and creation.
type SourceRow = (
    String,
    sqlx::types::Json<BTreeMap<String, String>>,
    DateTime<Utc>,
);

/// The longest catalog key: a job runner takes a job's source as
/// `^[a-z0-9_]{1,63}$`, and a catalog's key goes as its source.
const MAX_KEY: usize = 63;

/// The key of `database`'s catalog on `source` (decision 0108), other than
/// the source's own database: `<source>__<database>` in Trino's names
/// (lower case, `_` for the rest), cut and made unique by a digest when
/// it would be too long.
pub fn key_for(source: &str, database: &str) -> String {
    let db: String = database
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    let key = format!("{source}__{db}");
    if key.len() <= MAX_KEY {
        return key;
    }
    let digest = format!(
        "{:x}",
        Sha256::digest(format!("{source}/{database}").as_bytes())
    );
    format!("{}_{}", &key[..MAX_KEY - 9], &digest[..8])
}

/// What a catalog reads: a source, and a database of its server other
/// than its own (`None`: the source's own database, catalog `src_<source>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub source: String,
    pub database: Option<String>,
}

/// The catalog a key names: a saved source's own, or another database of
/// a source as it was opened or mapped; `None` for neither (deleted).
pub async fn resolve(pool: &PgPool, key: &str) -> Result<Option<Target>, sqlx::Error> {
    if crate::source_store::exists(pool, key).await? {
        return Ok(Some(Target {
            source: key.to_string(),
            database: None,
        }));
    }
    let row: Option<(String, String)> =
        sqlx::query_as("SELECT source, database FROM quality.source_catalogs WHERE key = $1")
            .bind(key)
            .fetch_optional(pool)
            .await?;
    Ok(row.map(|(source, database)| Target {
        source,
        database: Some(database),
    }))
}

/// The key of the catalog that reads `database` on `source`: the source
/// itself for its own database (or none named), else that database's,
/// kept from now on (`made`) or only looked up (`None` when never opened
/// or mapped).
pub async fn key_of(
    pool: &PgPool,
    source: &str,
    database: Option<&str>,
    made: bool,
) -> Result<Option<String>, sqlx::Error> {
    let Some(db) = database else {
        return Ok(Some(source.to_string()));
    };
    let own = crate::source_store::database_of(pool, source).await?;
    if own
        .as_deref()
        .is_some_and(|o| crate::mapping::same_name(db, o))
    {
        return Ok(Some(source.to_string()));
    }
    let kept: Option<String> = sqlx::query_scalar(
        "SELECT key FROM quality.source_catalogs WHERE source = $1 AND lower(database) = lower($2)",
    )
    .bind(source)
    .bind(db)
    .fetch_optional(pool)
    .await?;
    if kept.is_some() || !made {
        return Ok(kept);
    }
    sqlx::query_scalar(
        "INSERT INTO quality.source_catalogs (key, source, database) VALUES ($1, $2, $3)
         ON CONFLICT (source, database) DO UPDATE SET source = EXCLUDED.source
         RETURNING key",
    )
    .bind(key_for(source, db))
    .bind(source)
    .bind(db)
    .fetch_one(pool)
    .await
    .map(Some)
}

/// Where a cut of `dataset` reads (decision 0108, point 5): the source, the
/// server it points at now and the table by its full name, kept by the cut
/// it is for, replacing a retry's.
pub async fn record_origin(
    pool: &PgPool,
    dataset: &str,
    cut: &str,
    source: &str,
    table: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO quality.cut_origins (dataset, cut, source, server, table_name)
         SELECT $1, $2::date, $3, (SELECT fields->>'host' FROM quality.sources WHERE name = $3), $4
         ON CONFLICT (dataset, cut) DO UPDATE
            SET source = EXCLUDED.source, server = EXCLUDED.server,
                table_name = EXCLUDED.table_name, read_at = now()",
    )
    .bind(dataset)
    .bind(cut)
    .bind(source)
    .bind(table)
    .execute(pool)
    .await?;
    Ok(())
}

/// The catalogs of `source`: its own and every other database's, by key.
pub async fn keys(pool: &PgPool, source: &str) -> Result<Vec<String>, sqlx::Error> {
    let mut out = vec![source.to_string()];
    out.extend(
        sqlx::query_scalar::<_, String>(
            "SELECT key FROM quality.source_catalogs WHERE source = $1 ORDER BY key",
        )
        .bind(source)
        .fetch_all(pool)
        .await?,
    );
    Ok(out)
}

/// A source's fields with another database of its server in place of its
/// own (Oracle's service, PostgreSQL's and SQL Server's database).
pub fn in_database(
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

/// What the catalog `key` is to be, as its source is saved now; `None`
/// when it is not saved (deleted) or Trino does not read it.
pub async fn wanted(pool: &PgPool, key: &str) -> Result<Option<Wanted>, sqlx::Error> {
    let Some(target) = resolve(pool, key).await? else {
        return Ok(None);
    };
    let row: Option<SourceRow> =
        sqlx::query_as("SELECT driver, fields, created_at FROM quality.sources WHERE name = $1")
            .bind(&target.source)
            .fetch_optional(pool)
            .await?;
    Ok(row.and_then(|(driver, fields, created_at)| {
        let fields = in_database(&driver, &fields.0, target.database.as_deref());
        let connection_url = connection_url(&driver, &fields)?;
        Some(Wanted {
            fingerprint: fingerprint(&driver, &connection_url, created_at),
            driver,
            connection_url,
        })
    }))
}

/// The `catalog` step that comes first in a chain reading the catalog
/// `source` (a source's, or a key of another database's): a setup, run
/// only when `fingerprint` is not the one last made.
pub fn setup_step(source: &str, fingerprint: &str) -> Step {
    Step {
        kind: KIND.into(),
        parameters: json!({ "source": source }),
        setup: Some(Setup {
            key: format!("source:{source}"),
            fingerprint: fingerprint.into(),
        }),
    }
}

/// Queues a `catalog` job for `source`: one that drops its catalog once
/// the source is deleted.
pub async fn queue(tx: &mut Transaction<'_, Postgres>, source: &str) -> Result<Uuid, sqlx::Error> {
    queue_job(tx, KIND, None, &json!({ "source": source })).await
}

/// Queues the drop of a deleted source's catalogs, by the keys it had
/// (taken before it was deleted, which takes its databases' with it). The
/// source is deleted either way: a drop that could not be queued is logged.
pub async fn drop_after_delete(pool: &PgPool, keys: &[String]) {
    let queued = async {
        let mut tx = pool.begin().await?;
        for key in keys {
            queue(&mut tx, key).await?;
        }
        tx.commit().await
    };
    if let Err(e) = queued.await {
        tracing::warn!(?keys, "dropping the catalogs after deleting: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect()
    }

    #[test]
    fn each_driver_names_its_url_with_no_secret() {
        let pg = fields(&[("host", "db"), ("database", "core"), ("password", "x")]);
        assert_eq!(
            connection_url("postgres", &pg).as_deref(),
            Some("jdbc:postgresql://db:5432/core")
        );
        let my = fields(&[("host", "db"), ("port", "3307"), ("database", "core")]);
        assert_eq!(
            connection_url("mysql", &my).as_deref(),
            Some("jdbc:mysql://db:3307")
        );
        let ora = fields(&[("host", "db"), ("service", "ORCL")]);
        assert_eq!(
            connection_url("oracle", &ora).as_deref(),
            Some("jdbc:oracle:thin:@//db:1521/ORCL")
        );
        let ms = fields(&[
            ("host", "sqlserver"),
            ("database", "demo"),
            ("options", "encrypt=false"),
            ("trust_server_certificate", "true"),
        ]);
        assert_eq!(
            connection_url("sqlserver", &ms).as_deref(),
            Some(
                "jdbc:sqlserver://sqlserver:1433;databaseName=demo;\
                 trustServerCertificate=true;encrypt=false"
            )
        );
        let pg_opts = fields(&[("host", "db"), ("database", "c"), ("options", "?ssl=true")]);
        assert_eq!(
            connection_url("postgres", &pg_opts).as_deref(),
            Some("jdbc:postgresql://db:5432/c?ssl=true")
        );
        assert_eq!(connection_url("openedge", &pg), None);
        assert_eq!(connection_url("postgres", &fields(&[("host", "db")])), None);
    }

    #[test]
    fn another_database_s_key_is_in_trinos_names_and_never_too_long() {
        assert_eq!(
            key_for("sqlserver_transaccional", "DMBdAgencias"),
            "sqlserver_transaccional__dmbdagencias"
        );
        assert_eq!(key_for("s", "Ventas 2024-Q1"), "s__ventas_2024_q1");
        let long = key_for(&"s".repeat(40), &"Base".repeat(10));
        assert_eq!(long.len(), 63);
        assert_ne!(long, key_for(&"s".repeat(40), &"Base".repeat(11)));
        assert!(long
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'));
        let ms = fields(&[("host", "h"), ("database", "DMTransaccional")]);
        assert_eq!(
            connection_url(
                "sqlserver",
                &in_database("sqlserver", &ms, Some("DMBdAgencias"))
            )
            .as_deref(),
            Some("jdbc:sqlserver://h:1433;databaseName=DMBdAgencias")
        );
        assert_eq!(in_database("sqlserver", &ms, None), ms);
    }

    #[test]
    fn the_setup_runs_again_when_the_catalog_or_the_source_changes() {
        let at = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
        let later = DateTime::from_timestamp(1_700_000_001, 0).unwrap();
        let one = fingerprint("postgres", "jdbc:postgresql://db:5432/c", at);
        assert_eq!(
            one,
            fingerprint("postgres", "jdbc:postgresql://db:5432/c", at)
        );
        assert_ne!(
            one,
            fingerprint("postgres", "jdbc:postgresql://db:5433/c", at)
        );
        assert_ne!(
            one,
            fingerprint("postgres", "jdbc:postgresql://db:5432/c", later)
        );
        let step = setup_step("core", &one);
        assert_eq!(step.kind, KIND);
        assert_eq!(step.parameters, json!({ "source": "core" }));
        let setup = step.setup.unwrap();
        assert_eq!(
            (setup.key.as_str(), setup.fingerprint.len()),
            ("source:core", 64)
        );
    }
}

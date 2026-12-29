//! What each SQL source's engine last said (`quality.source_engines`,
//! [`crate::source_engine`]): kept from its own listing's answer, forgotten
//! when its fields change, read back as the sources sharing an engine; or
//! that it could not be read ([`unread`], migration 0037), so its next
//! listings leave the question out until its connection is saved again.

use std::collections::BTreeMap;

use serde_json::Value;
use sqlx::{PgPool, Postgres, Transaction};

use crate::source_engine::{self, Known};

/// Keeps the engine's answer for `source` (a row of the listing's
/// [`source_engine::STATEMENT`]): `engine_id`, `label`. An answer that says
/// nothing forgets the earlier one.
pub(crate) async fn store(
    tx: &mut Transaction<'_, Postgres>,
    source: &str,
    row: &[Value],
) -> Result<(), sqlx::Error> {
    let text = |i: usize| row.get(i).and_then(Value::as_str).unwrap_or("");
    let Some(id) = source_engine::normalize(text(0)) else {
        return forget(&mut **tx, source).await;
    };
    let label = source_engine::label(text(1));
    sqlx::query(
        "INSERT INTO quality.source_engines (source, engine_id, label) VALUES ($1, $2, $3)
         ON CONFLICT (source) DO UPDATE SET engine_id = EXCLUDED.engine_id,
                label = EXCLUDED.label, unread = NULL, read_at = now()",
    )
    .bind(source)
    .bind(id)
    .bind(label)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Forgets what `source`'s engine said (its fields changed: the next
/// listing asks again).
pub(crate) async fn forget<'e, E>(db: E, source: &str) -> Result<(), sqlx::Error>
where
    E: sqlx::PgExecutor<'e>,
{
    sqlx::query("DELETE FROM quality.source_engines WHERE source = $1")
        .bind(source)
        .execute(db)
        .await?;
    Ok(())
}

/// The listing of `source` was kept but its `engine` statement failed
/// (`class`: the run's error class): its identity is unknown, and its next
/// listings do not ask it ([`asks`]) until its connection is saved again
/// ([`retry`]).
pub(crate) async fn unread(
    tx: &mut Transaction<'_, Postgres>,
    source: &str,
    class: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO quality.source_engines (source, engine_id, label, unread)
         VALUES ($1, NULL, NULL, $2)
         ON CONFLICT (source) DO UPDATE SET engine_id = NULL, label = NULL,
                unread = EXCLUDED.unread, read_at = now()",
    )
    .bind(source)
    .bind(class)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Its next listing asks the engine again (its credentials were saved):
/// what could not be read is forgotten; an identity read stays until that
/// listing reads it again.
pub(crate) async fn retry<'e, E>(db: E, source: &str) -> Result<(), sqlx::Error>
where
    E: sqlx::PgExecutor<'e>,
{
    sqlx::query("DELETE FROM quality.source_engines WHERE source = $1 AND unread IS NOT NULL")
        .bind(source)
        .execute(db)
        .await?;
    Ok(())
}

/// Whether `source`'s listing asks which engine it reaches: not once it
/// could not be read, until its connection is saved again.
pub async fn asks(pool: &PgPool, source: &str) -> Result<bool, sqlx::Error> {
    let unread: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM quality.source_engines
                         WHERE source = $1 AND unread IS NOT NULL)",
    )
    .bind(source)
    .fetch_one(pool)
    .await?;
    Ok(!unread)
}

/// What a source's engine said, with the sources sharing it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Engine {
    /// Its engine's own name.
    pub label: String,
    /// The other sources on that engine, by name; none for most.
    pub others: Vec<String>,
}

/// Every source whose engine said who it is, with the other sources on
/// that engine.
pub async fn engines(pool: &PgPool) -> Result<BTreeMap<String, Engine>, sqlx::Error> {
    let rows: Vec<(String, String, String, String)> = sqlx::query_as(
        "SELECT s.name, s.driver, e.engine_id, e.label FROM quality.source_engines e
           JOIN quality.sources s ON s.name = e.source
          WHERE e.engine_id IS NOT NULL ORDER BY s.name",
    )
    .fetch_all(pool)
    .await?;
    let known: Vec<Known<'_>> = rows
        .iter()
        .map(|(n, d, e, _)| Known {
            source: n,
            driver: d,
            engine: Some(e),
        })
        .collect();
    let mut same = source_engine::same_engine(&known);
    Ok(rows
        .iter()
        .map(|(n, _, _, label)| {
            let others = same
                .remove(n.as_str())
                .unwrap_or_default()
                .into_iter()
                .map(str::to_owned)
                .collect();
            let e = Engine {
                label: label.clone(),
                others,
            };
            (n.clone(), e)
        })
        .collect())
}

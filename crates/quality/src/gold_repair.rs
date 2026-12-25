//! A gold table whose metadata Trino refuses, made again when it is empty
//! (2026-12-24). lake-1's clock fell ~70 s behind; RustFS wrote the new
//! Iceberg table `quality_gold.run_summary` of a layers bucket with its own
//! time while the snapshot carried Trino's, and Iceberg refuses metadata
//! updated more than a minute before its last snapshot: every later
//! install failed on `Error processing metadata for table
//! quality_gold.run_summary` (`GENERIC_INTERNAL_ERROR`), forever, until the
//! table was unregistered by hand.
//!
//! After an install fails so, [`sweep`] (the server's minute loop) asks the
//! lake, through the core, what each bucket's copy of each of gold's own
//! tables says (the same clock stamped every table made meanwhile, and the
//! install stops at the first): [`Facts`], its current snapshot's rows and
//! how far its update is behind its newest log entry, read as the catalog
//! serves it. Once per failed install. [`decide`]: one of
//! gold's own tables whose update is more than a minute behind and that
//! holds no row is dropped (no row can be lost) and the install queued
//! again at once, which makes it again; one holding rows, or whose rows its
//! metadata does not say, is never touched: the install is marked
//! [`BROKEN`] and an error names the table and asks for the lake machines'
//! clocks to be checked. Logged at WARN with the bucket, the table and the
//! cause; not audited (no person's request: quality audits a person's).

use std::collections::BTreeSet;

use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

use crate::lake::{TableCatalog, WAREHOUSE};

/// The reason an install is marked with when a broken table holds rows.
pub const BROKEN: &str = "table_metadata_broken";

/// gold's schema in every bucket.
pub const GOLD_SCHEMA: &str = "quality_gold";

/// Iceberg's limit: metadata updated more than this before its newest
/// snapshot or metadata log entry is refused.
pub const ICEBERG_SKEW_MS: i64 = 60_000;

/// What Trino says of a table whose metadata it cannot read.
const UNREADABLE: &str = "Error processing metadata for table ";

/// A table's metadata as the catalog serves it (the core's `GET
/// /v1/lake/namespaces/{ns}/tables/{t}`: `rows`, `updated_behind_ms`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Facts {
    /// Its current snapshot's rows; `None` when its metadata does not say.
    pub rows: Option<u64>,
    /// How far its `last-updated-ms` is before its newest log entry.
    pub updated_behind_ms: i64,
}

/// What to do with a bucket's copy of the table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Empty, one of gold's own, its metadata stamped by a clock behind:
    /// drop it, the next install makes it again.
    Remake,
    /// Broken so but holding rows (or not saying): never touched.
    Refuse,
    /// Not this copy (readable, or not one of gold's own tables).
    Leave,
}

/// The table (`schema`, `table`) Trino's message names, as it names it
/// (`Error processing metadata for table quality_gold.run_summary`).
pub fn unreadable_table(message: &str) -> Option<(String, String)> {
    let rest = &message[message.find(UNREADABLE)? + UNREADABLE.len()..];
    let name = rest
        .split(|c: char| c.is_whitespace() || c == ',' || c == ';')
        .next()?;
    let name = name.trim_end_matches(['.', ':']);
    let (schema, table) = name.split_once('.')?;
    let ok = |s: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    };
    (ok(schema) && ok(table) && !table.contains('.'))
        .then(|| (schema.to_string(), table.to_string()))
}

/// The tables `CREATE TABLE IF NOT EXISTS <catalog>."quality_gold"."<t>"`
/// statements make: gold's own, which [`decide`] may remake.
pub fn gold_tables<'a>(statements: impl IntoIterator<Item = &'a str>) -> BTreeSet<String> {
    let head = "CREATE TABLE IF NOT EXISTS ";
    let schema = format!("\"{GOLD_SCHEMA}\".\"");
    statements
        .into_iter()
        .filter_map(|sql| {
            let rest = sql.strip_prefix(head)?;
            let at = rest.find(&schema)? + schema.len();
            let name = &rest[at..];
            Some(name[..name.find('"')?].to_string())
        })
        .collect()
}

/// What to do with a bucket's copy of `schema.table` whose `facts` the
/// lake gave; `own`, gold's own tables ([`gold_tables`]).
pub fn decide(schema: &str, table: &str, own: &BTreeSet<String>, facts: Facts) -> Verdict {
    if schema != GOLD_SCHEMA || !own.contains(table) || facts.updated_behind_ms <= ICEBERG_SKEW_MS {
        return Verdict::Leave;
    }
    match facts.rows {
        Some(0) => Verdict::Remake,
        _ => Verdict::Refuse,
    }
}

/// The table a failed install's report names in its failed statement's
/// message, if Trino said it could not read its metadata.
pub fn failed_on(report: &Value) -> Option<(String, String)> {
    report["statements"]
        .as_array()?
        .iter()
        .filter(|s| s["state"] == "failed")
        .find_map(|s| unreadable_table(s["message"].as_str()?))
}

/// A table's facts, as the lake gives them.
#[async_trait::async_trait]
pub trait TableFacts: Send + Sync {
    /// `None` when the bucket has no such table, or its lake does not read
    /// its metadata.
    async fn facts(
        &self,
        warehouse: &str,
        namespace: &str,
        table: &str,
    ) -> Result<Option<Facts>, String>;
}

/// What a sweep did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Swept {
    /// No failed install names a table it could not read.
    Nothing,
    /// These `bucket/table` dropped and the install queued again; `table`,
    /// the one the install named.
    Remade {
        table: String,
        buckets: Vec<String>,
        install: Option<Uuid>,
    },
    /// These `bucket/table` hold rows: nothing dropped, the install marked
    /// [`BROKEN`].
    Refused { table: String, buckets: Vec<String> },
}

/// The newest install, if it failed and nothing ran since: its id, its
/// parameters and its report.
async fn last_failed(pool: &PgPool) -> Result<Option<(Uuid, Value, Value)>, sqlx::Error> {
    sqlx::query_as::<_, (Uuid, Value, Value)>(
        "SELECT j.id, j.parameters, r.report FROM quality.jobs j
           JOIN quality.job_reports r ON r.run = j.id::text
          WHERE j.kind = $1 AND j.state = 'failed' AND coalesce(j.error, '') <> $2
            AND NOT EXISTS (SELECT 1 FROM quality.jobs l
                             WHERE l.kind = $1 AND l.created_at > j.created_at)
          ORDER BY j.created_at DESC LIMIT 1",
    )
    .bind(crate::gold_install::KIND)
    .bind(BROKEN)
    .fetch_optional(pool)
    .await
}

/// The failed installs already looked at (a sweep that ended without an
/// error): not asked again every minute while the next install waits.
fn looked_at() -> &'static std::sync::Mutex<BTreeSet<Uuid>> {
    static LOOKED: std::sync::OnceLock<std::sync::Mutex<BTreeSet<Uuid>>> =
        std::sync::OnceLock::new();
    LOOKED.get_or_init(Default::default)
}

/// After an install failed on a gold table Trino cannot read: each bucket
/// it installs (`qd-lake` and its layers buckets) asked for each of gold's
/// own tables' facts (`own`); [`Verdict::Remake`] dropped and the install
/// queued again with the same parameters, [`Verdict::Refuse`] marks the
/// install [`BROKEN`] (and nothing is dropped). Once per failed install.
pub async fn sweep(
    pool: &PgPool,
    lake: &dyn TableCatalogFacts,
    own: &BTreeSet<String>,
) -> Result<Swept, String> {
    let Some((job, parameters, report)) = last_failed(pool).await.map_err(|e| e.to_string())?
    else {
        return Ok(Swept::Nothing);
    };
    let Some((schema, named)) = failed_on(&report).filter(|(s, _)| s == GOLD_SCHEMA) else {
        return Ok(Swept::Nothing);
    };
    if looked_at()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .contains(&job)
    {
        return Ok(Swept::Nothing);
    }
    let mut buckets = vec![WAREHOUSE.to_string()];
    buckets.extend(
        crate::layers_install::of_parameters(&parameters)
            .0
            .into_iter()
            .map(|l| l.bucket),
    );
    let mut remake = Vec::new();
    let mut refused = Vec::new();
    for bucket in &buckets {
        for table in own {
            let Some(facts) = lake.facts(bucket, &schema, table).await? else {
                continue;
            };
            match decide(&schema, table, own, facts) {
                Verdict::Leave => {}
                Verdict::Remake => remake.push((bucket.clone(), table.clone(), facts)),
                Verdict::Refuse => {
                    tracing::error!(
                        bucket = %bucket,
                        table = %format!("{schema}.{table}"),
                        install = %job,
                        rows = ?facts.rows,
                        updated_behind_ms = facts.updated_behind_ms,
                        error = BROKEN,
                        cause = "its metadata was stamped by a clock more than a minute behind its snapshot",
                        "a gold table Trino cannot read holds rows: not touched; check the lake machines' clocks (qd doctor's clock line), then restore the table"
                    );
                    refused.push(format!("{bucket}/{table}"));
                }
            }
        }
    }
    let swept = if !refused.is_empty() {
        sqlx::query("UPDATE quality.jobs SET error = $2 WHERE id = $1")
            .bind(job)
            .bind(BROKEN)
            .execute(pool)
            .await
            .map_err(|e| e.to_string())?;
        Swept::Refused {
            table: format!("{schema}.{named}"),
            buckets: refused,
        }
    } else if remake.is_empty() {
        tracing::warn!(
            install = %job,
            table = %format!("{schema}.{named}"),
            "gold's install could not read a table, but no bucket's copy is stamped behind its snapshot: left as it is"
        );
        Swept::Nothing
    } else {
        let mut dropped = Vec::new();
        for (bucket, table, facts) in remake {
            lake.drop_table(&bucket, &schema, &table).await?;
            tracing::warn!(
                bucket = %bucket,
                table = %format!("{schema}.{table}"),
                install = %job,
                updated_behind_ms = facts.updated_behind_ms,
                cause = "its metadata was stamped by a clock more than a minute behind its snapshot",
                "a gold table Trino could not read held no row: dropped, gold's install makes it again"
            );
            dropped.push(format!("{bucket}/{table}"));
        }
        let install = again(pool, &parameters).await.map_err(|e| e.to_string())?;
        Swept::Remade {
            table: format!("{schema}.{named}"),
            buckets: dropped,
            install,
        }
    };
    looked_at()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(job);
    Ok(swept)
}

/// gold's install queued again now with `parameters`, unless one is
/// queued or running.
async fn again(pool: &PgPool, parameters: &Value) -> Result<Option<Uuid>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('quality.install'))")
        .execute(&mut *tx)
        .await?;
    let busy: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM quality.jobs WHERE kind = $1 AND state IN ('queued', 'running'))",
    )
    .bind(crate::gold_install::KIND)
    .fetch_one(&mut *tx)
    .await?;
    if busy {
        return Ok(None);
    }
    let job =
        crate::firing::queue_job(&mut tx, crate::gold_install::KIND, None, parameters).await?;
    tx.commit().await?;
    Ok(Some(job))
}

/// The lake's tables, with their facts: what [`sweep`] reads and drops.
pub trait TableCatalogFacts: TableCatalog + TableFacts {}
impl<T: TableCatalog + TableFacts> TableCatalogFacts for T {}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn own() -> BTreeSet<String> {
        gold_tables([
            "CREATE SCHEMA IF NOT EXISTS \"lake_x\".\"quality_gold\"",
            "CREATE TABLE IF NOT EXISTS \"lake_x\".\"quality_gold\".\"run_summary\" (dataset VARCHAR)",
            "CREATE TABLE IF NOT EXISTS \"lake_x\".\"quality_gold\".\"rule_details\" (x INT)",
            "CREATE OR REPLACE VIEW \"lake_x\".\"quality_gold\".\"v_run_summary\" AS SELECT 1",
            "CREATE TABLE IF NOT EXISTS \"lake_x\".\"quality_counts\".\"job_counts\" (x INT)",
        ])
    }

    #[test]
    fn gold_own_tables_are_the_ones_its_install_creates_in_quality_gold() {
        assert_eq!(
            own().into_iter().collect::<Vec<_>>(),
            ["rule_details", "run_summary"]
        );
    }

    #[test]
    fn trinos_message_names_the_table_it_cannot_read() {
        let m = "Error processing metadata for table quality_gold.run_summary";
        assert_eq!(
            unreadable_table(m),
            Some(("quality_gold".into(), "run_summary".into()))
        );
        assert_eq!(
            unreadable_table(&format!("statement install_275: Trino says: {m}.")),
            Some(("quality_gold".into(), "run_summary".into()))
        );
        assert_eq!(unreadable_table("Table 'x.y' does not exist"), None);
        assert_eq!(
            unreadable_table("Error processing metadata for table run_summary"),
            None
        );
        assert_eq!(
            unreadable_table("Error processing metadata for table a.b.c"),
            None
        );
    }

    #[test]
    fn an_empty_own_table_stamped_behind_is_remade_and_nothing_else() {
        let own = own();
        let behind = |rows| Facts {
            rows,
            updated_behind_ms: 71_000,
        };
        let g = GOLD_SCHEMA;
        assert_eq!(
            decide(g, "run_summary", &own, behind(Some(0))),
            Verdict::Remake
        );
        assert_eq!(
            decide(g, "run_summary", &own, behind(Some(3))),
            Verdict::Refuse
        );
        assert_eq!(
            decide(g, "run_summary", &own, behind(None)),
            Verdict::Refuse
        );
        let readable = Facts {
            rows: Some(0),
            updated_behind_ms: ICEBERG_SKEW_MS,
        };
        assert_eq!(decide(g, "run_summary", &own, readable), Verdict::Leave);
        assert_eq!(
            decide(g, "someone_elses", &own, behind(Some(0))),
            Verdict::Leave,
            "not one of gold's own"
        );
        assert_eq!(
            decide("ventas_silver", "run_summary", &own, behind(Some(0))),
            Verdict::Leave,
            "a dataset's layer: never"
        );
    }

    #[test]
    fn a_failed_installs_report_names_the_table_of_its_failed_statement() {
        let report = json!({ "state": "failed", "statements": [
            { "id": "install_1", "state": "done" },
            { "id": "install_275", "state": "failed",
              "message": "Error processing metadata for table quality_gold.run_summary" }
        ]});
        assert_eq!(
            failed_on(&report),
            Some(("quality_gold".into(), "run_summary".into()))
        );
        let other = json!({ "statements": [
            { "id": "install_3", "state": "failed", "message": "Access Denied: lake" }
        ]});
        assert_eq!(failed_on(&other), None);
    }
}

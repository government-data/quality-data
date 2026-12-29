//! How unique a chosen key is (decision 0111, the map form's key): before
//! a key is saved the form shows how many keys repeat, how many records
//! they hold and how many records have no whole key, counted with the very
//! normalization silver's `_entity_key` and gold's record key use
//! (`quality_rules_trino::key_duplicates`). Only those counts leave the
//! engine: never a key or a value.
//!
//! - A mapped dataset's check reads its newest cut's silver, pinned, as
//!   `job_sample_<d>`: a `test_rule` run that carries `check: key`. It
//!   needs `quality:ManageDatasets` on the dataset.
//! - A new table's check reads its source table, the key's columns typed
//!   as the proposal would map them, as the source's own user: a `records`
//!   run that carries `check: key`. It needs `quality:ManageDatasets` on
//!   the dataset and `quality:ViewSources` on the source, as the map's
//!   sample and a page of records do.
//!
//! The asker reads the counts back on `GET /quality/key-checks/{job}`; a
//! check is kept an hour.

use std::collections::BTreeSet;

use axum::http::StatusCode;
use chrono::NaiveDate;
use contracts::Caller;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::PgPool;
use utoipa::ToSchema;
use uuid::Uuid;

use super::Refused;
use crate::bundle::Expect;
use crate::draft_api::MANAGE;
use crate::job_inputs::FactsError;
use crate::mapping::Mapping;
use crate::run_rows_api::{internal, refused, Refusal, RunRows, ValuesRun};

/// The parameter that marks a check among `test_rule` and `records` runs.
pub const CHECK: &str = "key";
/// The id of the statement whose one row is the counts (as compiled).
pub const KEY_READ: &str = "key_check";

/// `POST …/key-check`'s body: the key, in the order chosen.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct KeyCheckBody {
    /// A mapped dataset's fields, or a new table's columns.
    pub key: Vec<String>,
}

/// A check queued.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct KeyCheckAsked {
    pub job: String,
    /// What it reads: `silver` (the cut's) or `source` (the table).
    pub read: String,
    /// The cut it reads, for `silver`.
    pub cut: Option<String>,
}

/// How unique the key is: counts only.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, ToSchema)]
pub struct KeyCounts {
    /// Every record read.
    pub records: i64,
    /// Records with no whole key: a part empty makes the key NULL.
    pub keyless: i64,
    /// Keys held by more than one record.
    pub repeated_keys: i64,
    /// The records holding them.
    pub repeated_records: i64,
}

/// A check as its asker sees it: `queued`, `running`, `done` or `failed`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct KeyCheckOut {
    pub state: String,
    /// The run's failure class, when it failed.
    pub error: Option<String>,
    pub read: String,
    pub cut: Option<String>,
    pub key: Vec<String>,
    pub counts: Option<KeyCounts>,
}

/// Why a key cannot be checked or saved as asked: empty (`key_empty`), a
/// name listed twice (`key_repeated`), or one that is not there
/// (`unknown_name`), each naming it.
pub fn checked_key(key: &[String], known: impl Fn(&str) -> bool) -> Result<(), Refused> {
    if key.is_empty() {
        return Err(Refused::new(StatusCode::UNPROCESSABLE_ENTITY, "key_empty"));
    }
    repeated_in(key)?;
    if let Some(unknown) = key.iter().find(|k| !known(k)) {
        return Err(Refused::new(StatusCode::UNPROCESSABLE_ENTITY, "unknown_name").with(unknown));
    }
    Ok(())
}

/// `key_repeated` when a name is listed twice (a key's parts are distinct).
pub fn repeated_in(key: &[String]) -> Result<(), Refused> {
    let mut seen = BTreeSet::new();
    match key.iter().find(|k| !seen.insert(k.as_str())) {
        Some(twice) => {
            Err(Refused::new(StatusCode::UNPROCESSABLE_ENTITY, "key_repeated").with(twice))
        }
        None => Ok(()),
    }
}

fn database(e: sqlx::Error) -> Refused {
    tracing::error!("key check: {e}");
    Refused::new(StatusCode::INTERNAL_SERVER_ERROR, "internal")
}

/// The dataset's newest cut whose silver a check may read: extracted and
/// derived (evaluating or done).
async fn newest_cut(pool: &PgPool, dataset: &str) -> Result<Option<NaiveDate>, sqlx::Error> {
    // Silver is there once the cut's derive run reported done (as
    // `cut_order` reads it); `bronze_snapshot` is written by nothing since
    // the runners took the jobs (2026-11-29), so it cannot say so.
    sqlx::query_scalar(
        "SELECT c.cut FROM quality.cuts c
          WHERE c.dataset = $1
            AND EXISTS (SELECT 1 FROM quality.job_bundles b
                          JOIN quality.job_reports r ON r.run = b.run
                         WHERE b.kind = 'derive' AND r.state = 'done'
                           AND b.dataset = c.dataset AND b.cut = c.cut)
          ORDER BY c.cut DESC LIMIT 1",
    )
    .bind(dataset)
    .fetch_optional(pool)
    .await
}

async fn queue(
    pool: &PgPool,
    kind: &str,
    dataset: Option<&str>,
    parameters: &Value,
) -> Result<Uuid, sqlx::Error> {
    // Waited for: before the scheduled work, and run once.
    sqlx::query_scalar(
        "INSERT INTO quality.jobs (kind, dataset, parameters, priority, max_attempts)
         VALUES ($1, $2, $3, 10, 1) RETURNING id",
    )
    .bind(kind)
    .bind(dataset)
    .bind(parameters)
    .fetch_one(pool)
    .await
}

/// Queues the check of `key` on the mapped `dataset`'s newest cut.
pub async fn ask_dataset(
    pool: &PgPool,
    catalog: &dyn crate::draft_api::DraftCatalog,
    caller: &Caller,
    dataset: &str,
    key: &[String],
) -> Result<KeyCheckAsked, Refused> {
    if !crate::source::valid_name(dataset) || !caller.can(MANAGE, &format!("dataset/{dataset}")) {
        return Err(Refused::new(StatusCode::FORBIDDEN, "forbidden"));
    }
    let cur = super::editor::current(catalog, dataset).await?;
    checked_key(key, |k| cur.mapping.fields.contains_key(k))?;
    if crate::layers::silver(&cur.mapping).is_none() {
        return Err(Refused::new(StatusCode::CONFLICT, "no_silver"));
    }
    let cut = newest_cut(pool, dataset)
        .await
        .map_err(database)?
        .ok_or(Refused::new(StatusCode::CONFLICT, "no_cut"))?
        .format("%Y-%m-%d")
        .to_string();
    let parameters = json!({
        "check": CHECK,
        "key": key,
        "cut": cut,
        "by": caller.account,
    });
    let job = queue(pool, crate::test_rule_run::KIND, Some(dataset), &parameters)
        .await
        .map_err(database)?;
    Ok(KeyCheckAsked {
        job: job.to_string(),
        read: "silver".into(),
        cut: Some(cut),
    })
}

/// One field of a new table's would-be key, as the proposal maps it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyPart {
    pub field: String,
    pub column: String,
    /// Silver's type: `text`, `number`, `date`, `boolean`.
    #[serde(rename = "type")]
    pub kind: String,
    pub semantic: Option<String>,
}

/// The would-be mapping of `parts` alone, written as a mapping is, so the
/// check types and normalizes them as the published dataset will.
pub fn parts_mapping(dataset: &str, parts: &[KeyPart]) -> Result<Mapping, String> {
    let mut fields = serde_json::Map::new();
    for p in parts {
        let mut f = json!({ "column": p.column, "type": p.kind });
        if let Some(s) = &p.semantic {
            f["semantic"] = json!(s);
        }
        fields.insert(p.field.clone(), f);
    }
    let doc = json!({
        "dataset": dataset,
        "source": "key_check",
        "key": parts.iter().map(|p| &p.field).collect::<Vec<_>>(),
        "fields": fields,
    });
    // JSON is YAML: the mapping's own parser reads it.
    Mapping::parse(&doc.to_string()).map_err(|e| format!("{e:?}"))
}

/// Queues the check of `key` (columns) on the sampled map `job`'s table.
pub async fn ask_map(
    pool: &PgPool,
    caller: &Caller,
    map: Uuid,
    key: &[String],
) -> Result<KeyCheckAsked, Refused> {
    let kept = super::sample::of(pool, map)
        .await
        .map_err(database)?
        .ok_or(Refused::new(StatusCode::NOT_FOUND, "not_sampled"))?;
    if !caller.can(MANAGE, &format!("dataset/{}", kept.dataset)) {
        return Err(Refused::new(StatusCode::FORBIDDEN, "forbidden"));
    }
    if kept.published {
        return Err(Refused::new(StatusCode::CONFLICT, "published"));
    }
    let m = match crate::map_run::job_of(pool, &map.to_string()).await {
        Ok(m) => m,
        Err(FactsError::Refused(why)) => return Err(Refused::new(StatusCode::CONFLICT, why)),
        Err(FactsError::Failed(e)) => {
            tracing::error!("key check: {e}");
            return Err(Refused::new(StatusCode::INTERNAL_SERVER_ERROR, "internal"));
        }
    };
    // The source's values are read: who may read its records.
    if !caller.can(crate::source_api::VIEW, &format!("source/{}", m.owner)) {
        return Err(Refused::new(StatusCode::FORBIDDEN, "forbidden"));
    }
    checked_key(key, |k| kept.profile.columns.iter().any(|c| c.name == k))?;
    let dims = crate::form_documents::catalog(pool)
        .await
        .map_err(database)?;
    let opts = super::choices::options(&super::choices::Choices {
        key: key.to_vec(),
        ..Default::default()
    });
    let p = crate::proposal::proposed(&kept.profile, &dims, &opts);
    let parts: Vec<KeyPart> = key
        .iter()
        .filter_map(|k| p.columns.iter().find(|c| &c.column == k))
        .map(|c| KeyPart {
            field: c.field.clone(),
            column: c.column.clone(),
            kind: c.silver.name().into(),
            semantic: c.semantic.map(|s| s.name().into()),
        })
        .collect();
    if parts.len() != key.len() || parts_mapping(&kept.dataset, &parts).is_err() {
        return Err(Refused::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "unknown_name",
        ));
    }
    let parameters = json!({
        "check": CHECK,
        "map": map,
        "key": key,
        "parts": parts,
        "source": m.source,
        "of": m.owner,
        "by": caller.account,
    });
    let job = queue(pool, crate::records_api::KIND, None, &parameters)
        .await
        .map_err(database)?;
    Ok(KeyCheckAsked {
        job: job.to_string(),
        read: "source".into(),
        cut: None,
    })
}

/// Whether the map `map` may be published with `key` (the user's ruling
/// of 2026-12-28: no publishing while the key check is under way): a
/// chosen key must have been checked on that map, the newest check of
/// exactly that key finished (counted, or failed). Still queued or
/// running, or done with its counts on their way: `key_check_running`;
/// never asked, or its counts gone (kept an hour): `key_not_checked`. No
/// key: nothing to check. The form keeps Publicar disabled meanwhile; this
/// holds for any client.
pub async fn publishable(pool: &PgPool, map: Uuid, key: &[String]) -> Result<(), Refused> {
    if key.is_empty() {
        return Ok(());
    }
    let newest: Option<(String, bool, bool)> = sqlx::query_as(
        "SELECT j.state, k.job IS NOT NULL,
                coalesce(j.finished_at, j.created_at) > now() - interval '5 minutes'
           FROM quality.jobs j LEFT JOIN quality.key_checks k ON k.job = j.id
          WHERE j.kind = $1 AND j.parameters->>'check' = $2
            AND j.parameters->>'map' = $3 AND j.parameters->'key' = $4
          ORDER BY j.created_at DESC LIMIT 1",
    )
    .bind(crate::records_api::KIND)
    .bind(CHECK)
    .bind(map.to_string())
    .bind(json!(key))
    .fetch_optional(pool)
    .await
    .map_err(database)?;
    match verdict(newest) {
        None => Ok(()),
        Some(code) => Err(Refused::new(StatusCode::CONFLICT, code).with_all(key.to_vec())),
    }
}

/// The refusal for the newest check of a key: its state, whether its
/// counts are kept and whether it ended (or began) in the last minutes.
fn verdict(newest: Option<(String, bool, bool)>) -> Option<&'static str> {
    match newest {
        None => Some("key_not_checked"),
        Some((state, _, _)) if state == "failed" => None,
        Some((state, true, _)) if state == "done" => None,
        Some((state, false, recent)) if state == "done" => Some(if recent {
            "key_check_running"
        } else {
            "key_not_checked"
        }),
        Some(_) => Some("key_check_running"),
    }
}

#[derive(sqlx::FromRow)]
struct CheckRow {
    state: String,
    error: Option<String>,
    kind: String,
    parameters: Value,
    records: Option<i64>,
    keyless: Option<i64>,
    repeated_keys: Option<i64>,
    repeated_records: Option<i64>,
}

/// The caller's check `job`: another's, or none, is `not_found`.
pub async fn read(pool: &PgPool, caller: &Caller, job: Uuid) -> Result<KeyCheckOut, Refused> {
    let row: Option<CheckRow> = sqlx::query_as(
        "SELECT j.state, j.error, j.kind, j.parameters,
                k.records, k.keyless, k.repeated_keys, k.repeated_records
           FROM quality.jobs j LEFT JOIN quality.key_checks k ON k.job = j.id
          WHERE j.id = $1 AND j.kind IN ($2, $3)
            AND j.parameters->>'check' = $4 AND j.parameters->>'by' = $5",
    )
    .bind(job)
    .bind(crate::test_rule_run::KIND)
    .bind(crate::records_api::KIND)
    .bind(CHECK)
    .bind(&caller.account)
    .fetch_optional(pool)
    .await
    .map_err(database)?;
    let row = row.ok_or(Refused::new(StatusCode::NOT_FOUND, "not_found"))?;
    let counts = match (
        row.records,
        row.keyless,
        row.repeated_keys,
        row.repeated_records,
    ) {
        (Some(records), Some(keyless), Some(repeated_keys), Some(repeated_records)) => {
            Some(KeyCounts {
                records,
                keyless,
                repeated_keys,
                repeated_records,
            })
        }
        _ => None,
    };
    // Done with no counts yet: its rows are on their way.
    let state = if row.state == "done" && counts.is_none() {
        "running".into()
    } else {
        row.state
    };
    let read = if row.kind == crate::records_api::KIND {
        "source"
    } else {
        "silver"
    };
    Ok(KeyCheckOut {
        state,
        error: row.error,
        read: read.into(),
        cut: row
            .parameters
            .get("cut")
            .and_then(Value::as_str)
            .map(str::to_owned),
        key: row
            .parameters
            .get("key")
            .and_then(|k| serde_json::from_value(k.clone()).ok())
            .unwrap_or_default(),
        counts,
    })
}

/// A check job as the compile reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyCheckJob {
    /// A mapped dataset's, on its cut's silver.
    Silver {
        dataset: String,
        cut: NaiveDate,
        key: Vec<String>,
    },
    /// A new table's, on the map `map`'s source table.
    Source {
        map: Uuid,
        source: String,
        key: Vec<String>,
        parts: Vec<KeyPart>,
    },
}

/// The run `run`, when it is a key check: `None` for any other run.
pub async fn job_of(pool: &PgPool, run: &str) -> Result<Option<KeyCheckJob>, FactsError> {
    let Ok(id) = Uuid::parse_str(run) else {
        return Ok(None);
    };
    let found: Option<(String, Option<String>, Value)> = sqlx::query_as(
        "SELECT kind, dataset, parameters FROM quality.jobs
          WHERE id = $1 AND parameters->>'check' = $2",
    )
    .bind(id)
    .bind(CHECK)
    .fetch_optional(pool)
    .await
    .map_err(|e| FactsError::Failed(e.to_string()))?;
    let Some((kind, dataset, p)) = found else {
        return Ok(None);
    };
    let incomplete = FactsError::Refused("job_incomplete");
    let key: Vec<String> = p
        .get("key")
        .and_then(|k| serde_json::from_value(k.clone()).ok())
        .filter(|k: &Vec<String>| !k.is_empty())
        .ok_or(FactsError::Refused("job_incomplete"))?;
    if kind == crate::test_rule_run::KIND {
        let cut = p
            .get("cut")
            .and_then(Value::as_str)
            .and_then(|c| NaiveDate::parse_from_str(c, "%Y-%m-%d").ok())
            .ok_or(FactsError::Refused("job_incomplete"))?;
        return Ok(Some(KeyCheckJob::Silver {
            dataset: dataset.ok_or(incomplete)?,
            cut,
            key,
        }));
    }
    let text = |k: &str| p.get(k).and_then(Value::as_str).map(str::to_owned);
    let map = text("map")
        .and_then(|m| Uuid::parse_str(&m).ok())
        .ok_or(FactsError::Refused("job_incomplete"))?;
    let parts: Vec<KeyPart> = p
        .get("parts")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .ok_or(FactsError::Refused("job_incomplete"))?;
    Ok(Some(KeyCheckJob::Source {
        map,
        source: text("source").ok_or(incomplete)?,
        key,
        parts,
    }))
}

/// The counts of a check's one row, kept for its asker.
pub(crate) async fn take(pool: &PgPool, run: &ValuesRun, rows: &RunRows) -> Result<(), Refusal> {
    let declared = run
        .bundle
        .statements
        .iter()
        .any(|s| s.id == rows.statement && matches!(s.expects, Expect::Values { .. }));
    if rows.statement != KEY_READ || !declared {
        return Err(refused(StatusCode::UNPROCESSABLE_ENTITY, "not_the_check"));
    }
    let n = |i: usize| rows.rows.first()?.get(i)?.as_i64();
    let (Some(records), Some(keyless), Some(repeated_keys), Some(repeated_records)) =
        (n(0), n(1), n(2), n(3))
    else {
        return Err(refused(StatusCode::UNPROCESSABLE_ENTITY, "not_the_check"));
    };
    let id =
        Uuid::parse_str(&run.run).map_err(|_| refused(StatusCode::BAD_REQUEST, "invalid_run"))?;
    sqlx::query("DELETE FROM quality.key_checks WHERE created_at < now() - interval '1 hour'")
        .execute(pool)
        .await
        .map_err(internal)?;
    sqlx::query(
        "INSERT INTO quality.key_checks (job, records, keyless, repeated_keys, repeated_records)
         VALUES ($1, $2, $3, $4, $5)
         ON CONFLICT (job) DO UPDATE SET records = EXCLUDED.records,
             keyless = EXCLUDED.keyless, repeated_keys = EXCLUDED.repeated_keys,
             repeated_records = EXCLUDED.repeated_records",
    )
    .bind(id)
    .bind(records)
    .bind(keyless)
    .bind(repeated_keys)
    .bind(repeated_records)
    .execute(pool)
    .await
    .map_err(internal)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn a_key_is_whole_distinct_and_known() {
        let known = |k: &str| ["Nit", "Tipo"].contains(&k);
        assert!(checked_key(&names(&["Nit", "Tipo"]), known).is_ok());
        let empty = checked_key(&[], known).unwrap_err();
        assert_eq!(
            (empty.status, empty.error),
            (StatusCode::UNPROCESSABLE_ENTITY, "key_empty")
        );
        let twice = checked_key(&names(&["Nit", "Tipo", "Nit"]), known).unwrap_err();
        assert_eq!(
            (twice.error, twice.detail),
            ("key_repeated", names(&["Nit"]))
        );
        let unknown = checked_key(&names(&["Nit", "Otro"]), known).unwrap_err();
        assert_eq!(
            (unknown.error, unknown.detail),
            ("unknown_name", names(&["Otro"]))
        );
        assert!(repeated_in(&[]).is_ok());
    }

    #[test]
    fn a_new_tables_parts_make_the_mapping_the_check_types_by() {
        let parts = vec![
            KeyPart {
                field: "Nit".into(),
                column: "NIT \"x\"".into(),
                kind: "text".into(),
                semantic: Some("document".into()),
            },
            KeyPart {
                field: "Tipo".into(),
                column: "tipo".into(),
                kind: "number".into(),
                semantic: None,
            },
        ];
        let m = parts_mapping("clientes", &parts).unwrap();
        assert_eq!(m.key, names(&["Nit", "Tipo"]));
        assert_eq!(m.fields["Nit"].value.column, "NIT \"x\"");
        assert_eq!(
            m.fields["Nit"].value.semantic,
            Some(crate::mapping::Semantic::Document)
        );
        assert_eq!(m.fields["Tipo"].value.kind, crate::mapping::Kind::Number);
        let bad = KeyPart {
            kind: "nope".into(),
            ..parts[1].clone()
        };
        assert!(parts_mapping("clientes", &[bad]).is_err());
    }

    #[test]
    fn a_key_is_published_once_its_check_ended() {
        let row = |s: &str, counted: bool, recent: bool| Some((s.to_string(), counted, recent));
        assert_eq!(verdict(None), Some("key_not_checked"));
        assert_eq!(
            verdict(row("queued", false, true)),
            Some("key_check_running")
        );
        assert_eq!(
            verdict(row("running", false, true)),
            Some("key_check_running")
        );
        assert_eq!(verdict(row("done", false, true)), Some("key_check_running"));
        assert_eq!(verdict(row("done", false, false)), Some("key_not_checked"));
        assert_eq!(verdict(row("done", true, false)), None);
        assert_eq!(verdict(row("failed", false, false)), None);
    }

    #[test]
    fn the_answer_holds_counts_never_values() {
        let out = KeyCheckOut {
            state: "done".into(),
            error: None,
            read: "silver".into(),
            cut: Some("2026-12-20".into()),
            key: names(&["Nit"]),
            counts: Some(KeyCounts {
                records: 10,
                keyless: 1,
                repeated_keys: 2,
                repeated_records: 5,
            }),
        };
        let v = serde_json::to_value(&out).unwrap();
        let counts = v["counts"].as_object().unwrap();
        assert_eq!(counts.len(), 4);
        assert!(counts.values().all(Value::is_i64));
    }
}

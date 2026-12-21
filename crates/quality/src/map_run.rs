//! A `map` job run on Trino (decision 0038; decision 0090, ruling 79): the
//! table asked, from the job a person queued, profiled over a sample as
//! one values read of the source; its row of counts, posted on the values
//! route, becomes the table's profile and the dataset's proposal as a
//! worker's report does.

use axum::http::StatusCode;
use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

use crate::job_inputs::FactsError;
use crate::mapping::same_name;
use crate::proposal::{ColumnProfile, Looks, Patterns, TableProfile};
use crate::run_rows_api::{internal, refused, Refusal, RunRows, ValuesRun};
use crate::source_tables::{self, SourceColumn};

/// The job's kind.
pub const KIND: &str = "map";
/// The id of the statement whose row is the profile.
pub const PROFILE_READ: &str = "profile";
/// The sample when the job names none (decision 0038).
pub const SAMPLE: u64 = 10_000;
/// A column's aggregates in the profile's row: empty, distinct, shortest,
/// longest, one per pattern, then the owners' keys when asked.
const PER_COLUMN: usize = 4 + 6;
/// The parameter carrying the owners' directory keys (decision 0112).
pub const OWNER_KEYS: &str = "owner_keys";
/// The most directory keys a map counts its columns' values against; a
/// bigger directory is not counted (no owners' column proposed).
pub const MAX_OWNER_KEYS: usize = 5_000;

/// A queued map as the compile reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapJob {
    pub dataset: String,
    /// The catalog the job reads: the source's, or another database's key
    /// (decision 0108), as the job runner names its source.
    pub source: String,
    /// The source the mapping reads from (`from.source`).
    pub owner: String,
    /// The table as the job asked it.
    pub table: String,
    /// Its schema and name in the source's last listing.
    pub schema: String,
    pub name: String,
    /// Its columns in the source's order, with the type Trino lists.
    pub columns: Vec<SourceColumn>,
    pub sample: u64,
    pub patterns: Patterns,
    /// The owners' directory keys each column's values are counted
    /// against; empty without a directory (or one too big).
    pub owner_keys: Vec<String>,
    parameters: Value,
}

fn failed(e: sqlx::Error) -> FactsError {
    FactsError::Failed(e.to_string())
}

/// A column Trino lists as bytes (`varbinary`: SQL Server's `rowversion`,
/// `binary`, `varbinary`, `image`): never profiled nor proposed, as no
/// field type reads it (Trino casts no `varbinary` to text). An `upsert`
/// may still advance by it (`from.load.version`), which need not be mapped.
pub fn is_binary(data_type: &str) -> bool {
    data_type
        .trim()
        .to_ascii_lowercase()
        .starts_with("varbinary")
}

/// The `map` job `run` (its binary and provenance columns left out), its table found in its source's last listing: by
/// `schema.table`, or by a name only one schema has.
pub async fn job_of(pool: &PgPool, run: &str) -> Result<MapJob, FactsError> {
    let id = Uuid::parse_str(run).map_err(|_| FactsError::Refused("invalid_run"))?;
    let found: Option<(Option<String>, Value)> =
        sqlx::query_as("SELECT dataset, parameters FROM quality.jobs WHERE id = $1 AND kind = $2")
            .bind(id)
            .bind(KIND)
            .fetch_optional(pool)
            .await
            .map_err(failed)?;
    let (dataset, parameters) = found.ok_or(FactsError::Refused("no_job"))?;
    let dataset = dataset.ok_or(FactsError::Refused("job_incomplete"))?;
    let text = |key: &str| {
        parameters
            .get(key)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or(FactsError::Refused("job_incomplete"))
    };
    let (source, table) = (text("source")?, text("table")?);
    let listing = source_tables::view(pool, &source).await.map_err(failed)?;
    let owner = crate::source_catalog::resolve(pool, &source)
        .await
        .map_err(failed)?
        .map_or_else(|| source.clone(), |t| t.source);
    // `schema.table` or a full name, whose database the source reads (0108).
    let read = crate::mapping::ReadFrom {
        source: source.clone(),
        table: table.clone(),
        window: None,
        load: None,
    };
    let (in_schema, name) = read.schema_and_table();
    // A file's provenance columns are the platform's, never a field.
    let driver = crate::source_store::driver_of(pool, &owner)
        .await
        .map_err(failed)?;
    let mut matching = listing
        .tables
        .iter()
        .filter(|t| same_name(name, &t.name) && in_schema.is_none_or(|s| same_name(s, &t.schema)));
    let (Some(t), None) = (matching.next(), matching.next()) else {
        return Err(FactsError::Refused("table_not_listed"));
    };
    Ok(MapJob {
        dataset,
        source,
        owner,
        schema: t.schema.clone(),
        name: t.name.clone(),
        columns: t
            .columns
            .iter()
            .filter(|c| !is_binary(&c.data_type))
            .filter(|c| !crate::source_kind::is_provenance(driver.as_deref(), &c.name))
            .cloned()
            .collect(),
        table,
        sample: parameters
            .get("sample")
            .and_then(Value::as_u64)
            .unwrap_or(SAMPLE),
        patterns: Patterns::of_job(&parameters),
        owner_keys: parameters
            .get(OWNER_KEYS)
            .and_then(Value::as_array)
            .map(|keys| {
                keys.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default(),
        parameters,
    })
}

/// The owners' directory keys a map counts its columns against (decision
/// 0112): every code of `quality.owners`, or none when it has none or more
/// than [`MAX_OWNER_KEYS`].
pub async fn owner_keys(pool: &PgPool) -> Result<Vec<String>, sqlx::Error> {
    let keys: Vec<(String,)> =
        sqlx::query_as("SELECT code FROM quality.owners ORDER BY code LIMIT $1")
            .bind(i64::try_from(MAX_OWNER_KEYS + 1).unwrap_or(i64::MAX))
            .fetch_all(pool)
            .await?;
    if keys.len() > MAX_OWNER_KEYS {
        return Ok(Vec::new());
    }
    Ok(keys.into_iter().map(|(k,)| k).collect())
}

/// The table's profile from the row of counts: nullable as the listing
/// says (ruling 86), nullable when it does not; Trino names no primary
/// key, so none is the key and the person chooses it when mapping.
fn profile(job: &MapJob, row: &[Value]) -> Option<TableProfile> {
    let owners = usize::from(!job.owner_keys.is_empty());
    let per = PER_COLUMN + owners;
    if row.len() != 1 + job.columns.len() * per {
        return None;
    }
    let n = |i: usize| row[i].as_u64().unwrap_or(0);
    let length = |i: usize| row[i].as_u64().and_then(|l| u32::try_from(l).ok());
    let columns = job
        .columns
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let at = 1 + i * per;
            ColumnProfile {
                name: c.name.clone(),
                declared_type: c.data_type.clone(),
                nullable: c.nullable.unwrap_or(true),
                primary_key: false,
                empty: n(at),
                distinct: n(at + 1),
                min_length: length(at + 2),
                max_length: length(at + 3),
                looks: Looks {
                    email: n(at + 4),
                    mobile: n(at + 5),
                    document: n(at + 6),
                    date: n(at + 7),
                    number: n(at + 8),
                    flag: n(at + 9),
                },
                owner_keys: (owners == 1).then(|| n(at + PER_COLUMN)),
            }
        })
        .collect();
    Some(TableProfile {
        source: job.owner.clone(),
        table: job.table.clone(),
        row_estimate: None,
        sampled: n(0),
        columns,
    })
}

/// A map's row of counts: the table's profile kept for the form, which
/// the person publishes (decision 0111); nothing is written to the catalog
/// here.
pub(crate) async fn take(pool: &PgPool, run: &ValuesRun, rows: &RunRows) -> Result<(), Refusal> {
    if rows.statement != PROFILE_READ {
        return Err(refused(StatusCode::UNPROCESSABLE_ENTITY, "not_the_profile"));
    }
    let job = match job_of(pool, &run.run).await {
        Ok(job) => job,
        Err(FactsError::Refused(why)) => {
            return Err(refused(StatusCode::UNPROCESSABLE_ENTITY, why));
        }
        Err(FactsError::Failed(e)) => return Err(internal(e)),
    };
    let profile = rows
        .rows
        .first()
        .and_then(|row| profile(&job, row))
        .ok_or_else(|| refused(StatusCode::UNPROCESSABLE_ENTITY, "profile_invalid"))?;
    let id = Uuid::parse_str(&run.run)
        .map_err(|_| refused(StatusCode::UNPROCESSABLE_ENTITY, "invalid_run"))?;
    crate::map_form::sample::keep(pool, id, &job.dataset, &profile)
        .await
        .map_err(|e| internal(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_row_of_counts_is_the_tables_profile() {
        let job = MapJob {
            dataset: "clients".into(),
            source: "core".into(),
            owner: "core".into(),
            table: "public.clients".into(),
            schema: "public".into(),
            name: "clients".into(),
            columns: vec![SourceColumn {
                name: "email".into(),
                data_type: "varchar".into(),
                nullable: Some(false),
            }],
            sample: 40,
            patterns: Patterns::default(),
            owner_keys: Vec::new(),
            parameters: json!({}),
        };
        let row: Vec<Value> = [40, 20, 20, 15, 18, 20, 0, 0, 0, 0, 0]
            .into_iter()
            .map(Value::from)
            .collect();
        let p = profile(&job, &row).unwrap();
        assert_eq!(p.sampled, 40);
        let c = &p.columns[0];
        assert_eq!((c.empty, c.distinct, c.looks.email), (20, 20, 20));
        assert_eq!((c.min_length, c.max_length), (Some(15), Some(18)));
        assert!(!c.nullable && !c.primary_key);
        let mut short = row.clone();
        short.pop();
        assert!(profile(&job, &short).is_none());
        let mut empty = row.clone();
        empty[3] = Value::Null;
        assert_eq!(profile(&job, &empty).unwrap().columns[0].min_length, None);
        assert_eq!(p.columns[0].owner_keys, None);
        // Counted against the owners' keys: one more count per column, last.
        let keyed = MapJob {
            owner_keys: vec!["990001".into()],
            ..job
        };
        assert!(profile(&keyed, &row).is_none());
        let mut with_keys = row;
        with_keys.push(Value::from(17));
        assert_eq!(
            profile(&keyed, &with_keys).unwrap().columns[0].owner_keys,
            Some(17)
        );
    }
}

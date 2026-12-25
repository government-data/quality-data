//! The watch's rows (decision 0115, migrations 0023 and 0024): each series' baseline,
//! each load's observation and each load out of range.

use chrono::{DateTime, NaiveDate, Utc};
use quality_load_watch::{Band, Baseline, Measure, Verdict};
use serde::Serialize;
use sqlx::{PgPool, Postgres, Transaction};
use utoipa::ToSchema;

/// One load as measured.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Measured {
    pub run: String,
    pub source: String,
    pub table: String,
    pub dataset: String,
    pub cut: NaiveDate,
    pub read: Option<i64>,
    pub loaded: i64,
    pub rejected: Option<i64>,
    pub duration_ms: Option<i64>,
}

/// The series' baseline in `slot`, locked until the transaction ends.
pub async fn baseline_for_update(
    tx: &mut Transaction<'_, Postgres>,
    (source, table, slot): (&str, &str, &str),
) -> Result<Baseline, sqlx::Error> {
    let state: Option<sqlx::types::Json<Baseline>> = sqlx::query_scalar(
        "SELECT state FROM quality.load_baselines
          WHERE source = $1 AND source_table = $2 AND slot = $3 FOR UPDATE",
    )
    .bind(source)
    .bind(table)
    .bind(slot)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(state.map(|s| s.0).unwrap_or_default())
}

/// Keeps the series' baseline in `slot`.
pub async fn keep_baseline(
    tx: &mut Transaction<'_, Postgres>,
    (source, table, slot): (&str, &str, &str),
    b: &Baseline,
) -> Result<(), sqlx::Error> {
    let (direction, runs) = match &b.shift {
        Some(s) => (Some(s.direction.as_str()), s.values.len()),
        None => (None, 0),
    };
    sqlx::query(
        "INSERT INTO quality.load_baselines
             (source, source_table, slot, center, dispersion, n, state, shift_direction, shift_runs)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
         ON CONFLICT (source, source_table, slot) DO UPDATE
            SET center = EXCLUDED.center, dispersion = EXCLUDED.dispersion, n = EXCLUDED.n,
                state = EXCLUDED.state, shift_direction = EXCLUDED.shift_direction,
                shift_runs = EXCLUDED.shift_runs, updated_at = now()",
    )
    .bind(source)
    .bind(table)
    .bind(slot)
    .bind(b.center)
    .bind(b.dispersion)
    .bind(i32::try_from(b.n).unwrap_or(i32::MAX))
    .bind(sqlx::types::Json(b))
    .bind(direction.filter(|d| *d != "zero"))
    .bind(i32::try_from(runs).unwrap_or(0))
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// The series' baseline of `measure` in `slot`, locked until the
/// transaction ends.
pub async fn measure_baseline_for_update(
    tx: &mut Transaction<'_, Postgres>,
    (source, table, slot): (&str, &str, &str),
    measure: Measure,
) -> Result<Baseline, sqlx::Error> {
    let state: Option<sqlx::types::Json<Baseline>> = sqlx::query_scalar(
        "SELECT state FROM quality.load_measure_baselines
          WHERE source = $1 AND source_table = $2 AND measure = $3 AND slot = $4 FOR UPDATE",
    )
    .bind(source)
    .bind(table)
    .bind(measure.as_str())
    .bind(slot)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(state.map(|s| s.0).unwrap_or_default())
}

/// Keeps the series' baseline of `measure` in `slot`.
pub async fn keep_measure_baseline(
    tx: &mut Transaction<'_, Postgres>,
    (source, table, slot): (&str, &str, &str),
    measure: Measure,
    b: &Baseline,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO quality.load_measure_baselines
             (source, source_table, measure, slot, center, dispersion, n, state)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
         ON CONFLICT (source, source_table, measure, slot) DO UPDATE
            SET center = EXCLUDED.center, dispersion = EXCLUDED.dispersion, n = EXCLUDED.n,
                state = EXCLUDED.state, updated_at = now()",
    )
    .bind(source)
    .bind(table)
    .bind(measure.as_str())
    .bind(slot)
    .bind(b.center)
    .bind(b.dispersion)
    .bind(i32::try_from(b.n).unwrap_or(i32::MAX))
    .bind(sqlx::types::Json(b))
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// One of a load's other measures, judged.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Judged {
    pub measure: Measure,
    /// A share (0 to 1), or milliseconds.
    pub value: f64,
    pub band: Option<Band>,
    pub verdict: Verdict,
}

/// The `measures` column of a load's measures judged.
pub fn measures_json(judged: &[Judged]) -> Option<serde_json::Value> {
    if judged.is_empty() {
        return None;
    }
    let mut out = serde_json::Map::new();
    for j in judged {
        out.insert(
            j.measure.as_str().to_string(),
            serde_json::json!({
                "value": j.value,
                "low": j.band.map(|b| b.low),
                "high": j.band.map(|b| b.high),
                "verdict": j.verdict.label(),
                "direction": j.verdict.direction().map(quality_load_watch::Direction::as_str),
            }),
        );
    }
    Some(serde_json::Value::Object(out))
}

/// Keeps a load's observation (its rows' verdict, its other measures'
/// and whether the source tells the bell); its id, or `None` when the run
/// was kept already (a report is kept once).
pub async fn keep_observation(
    tx: &mut Transaction<'_, Postgres>,
    m: &Measured,
    slot: &str,
    (band, verdict): (Option<Band>, Verdict),
    (judged, bell): (&[Judged], bool),
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO quality.load_observations
             (run, source, source_table, dataset, cut, rows_read, rows_loaded, rows_rejected,
              duration_ms, slot, expected_low, expected_high, verdict, measures, bell)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)
         ON CONFLICT (run) DO NOTHING RETURNING id",
    )
    .bind(&m.run)
    .bind(&m.source)
    .bind(&m.table)
    .bind(&m.dataset)
    .bind(m.cut)
    .bind(m.read)
    .bind(m.loaded)
    .bind(m.rejected)
    .bind(m.duration_ms)
    .bind(slot)
    .bind(band.map(|b| b.low))
    .bind(band.map(|b| b.high))
    .bind(verdict.label())
    .bind(measures_json(judged))
    .bind(bell)
    .fetch_optional(&mut **tx)
    .await
}

/// Keeps a load out of range; a level shift's also marks the series'
/// earlier open ones on that side as part of it.
pub async fn keep_anomaly(
    tx: &mut Transaction<'_, Postgres>,
    (observation, m): (i64, &Measured),
    band: Option<Band>,
    verdict: Verdict,
) -> Result<Option<uuid::Uuid>, sqlx::Error> {
    let Some(direction) = verdict.direction() else {
        return Ok(None);
    };
    let shift = matches!(verdict, Verdict::LevelShift(_));
    if shift {
        sqlx::query(
            "UPDATE quality.load_anomalies SET state = 'level_shift'
              WHERE source = $1 AND source_table = $2 AND state = 'open' AND direction = $3",
        )
        .bind(&m.source)
        .bind(&m.table)
        .bind(direction.as_str())
        .execute(&mut **tx)
        .await?;
    }
    sqlx::query_scalar(
        "INSERT INTO quality.load_anomalies
             (observation, source, source_table, expected_low, expected_high, direction, state)
         VALUES ($1, $2, $3, $4, $5, $6, $7) RETURNING id",
    )
    .bind(observation)
    .bind(&m.source)
    .bind(&m.table)
    .bind(band.map(|b| b.low))
    .bind(band.map(|b| b.high))
    .bind(direction.as_str())
    .bind(if shift { "level_shift" } else { "open" })
    .fetch_one(&mut **tx)
    .await
    .map(Some)
}

/// One load of a series, as the source's page lists it.
#[derive(Debug, Clone, Serialize, ToSchema, sqlx::FromRow)]
pub struct LoadRow {
    pub id: i64,
    pub run: String,
    pub dataset: String,
    #[schema(value_type = String, format = Date)]
    pub cut: NaiveDate,
    pub rows_read: Option<i64>,
    pub rows_loaded: i64,
    pub rows_rejected: Option<i64>,
    pub duration_ms: Option<i64>,
    pub slot: String,
    pub expected_low: Option<f64>,
    pub expected_high: Option<f64>,
    pub verdict: String,
    #[schema(value_type = String, format = DateTime)]
    pub at: DateTime<Utc>,
}

/// A load out of range, as the source's page lists it.
#[derive(Debug, Clone, Serialize, ToSchema, sqlx::FromRow)]
pub struct AnomalyRow {
    #[schema(value_type = String)]
    pub id: uuid::Uuid,
    pub observation: i64,
    pub source_table: String,
    pub dataset: String,
    #[schema(value_type = String, format = Date)]
    pub cut: NaiveDate,
    pub run: String,
    pub rows_loaded: i64,
    pub expected_low: Option<f64>,
    pub expected_high: Option<f64>,
    pub direction: String,
    pub state: String,
    pub decided_by: Option<String>,
    /// Who decided, by e-mail, when the platform's accounts answer.
    #[sqlx(skip)]
    pub decided_by_email: Option<String>,
    #[schema(value_type = Option<String>, format = DateTime)]
    pub decided_at: Option<DateTime<Utc>>,
    pub reason: Option<String>,
    #[schema(value_type = String, format = DateTime)]
    pub at: DateTime<Utc>,
}

/// A series' baseline in one slot, as the page shows it.
#[derive(Debug, Clone, Serialize, ToSchema, sqlx::FromRow)]
pub struct BaselineRow {
    pub source_table: String,
    pub slot: String,
    pub center: f64,
    pub dispersion: f64,
    pub n: i32,
    pub shift_direction: Option<String>,
    pub shift_runs: i32,
    #[schema(value_type = String, format = DateTime)]
    pub updated_at: DateTime<Utc>,
}

const LOAD_COLUMNS: &str = "id, run, dataset, cut, rows_read, rows_loaded, rows_rejected,
       duration_ms, slot, expected_low, expected_high, verdict, at";

/// A load and its series' table.
#[derive(sqlx::FromRow)]
struct TableLoad {
    source: String,
    source_table: String,
    #[sqlx(flatten)]
    load: LoadRow,
}

/// The source's last `per_table` loads of each series, newest first.
pub async fn recent(
    pool: &PgPool,
    source: &str,
    per_table: i64,
) -> Result<Vec<(String, LoadRow)>, sqlx::Error> {
    let rows: Vec<TableLoad> = sqlx::query_as(&format!(
        "SELECT source, source_table, {LOAD_COLUMNS} FROM (
             SELECT o.*, row_number() OVER (PARTITION BY source_table ORDER BY at DESC, id DESC) AS k
               FROM quality.load_observations o WHERE source = $1) o
          WHERE k <= $2 ORDER BY source_table, at DESC, id DESC"
    ))
    .bind(source)
    .bind(per_table)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|r| (r.source_table, r.load)).collect())
}

/// The source's baselines.
pub async fn baselines(pool: &PgPool, source: &str) -> Result<Vec<BaselineRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT source_table, slot, center, dispersion, n, shift_direction, shift_runs, updated_at
           FROM quality.load_baselines WHERE source = $1 ORDER BY source_table, slot",
    )
    .bind(source)
    .fetch_all(pool)
    .await
}

const ANOMALY_COLUMNS: &str = "a.id, a.observation, a.source_table, o.dataset, o.cut, o.run,
       o.rows_loaded, a.expected_low, a.expected_high, a.direction, a.state, a.decided_by,
       a.decided_at, a.reason, a.at";

/// The source's loads out of range: every open one and the last 50 others.
pub async fn anomalies(pool: &PgPool, source: &str) -> Result<Vec<AnomalyRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {ANOMALY_COLUMNS} FROM quality.load_anomalies a
           JOIN quality.load_observations o ON o.id = a.observation
          WHERE a.source = $1
            AND (a.state = 'open' OR a.id IN (
                 SELECT id FROM quality.load_anomalies WHERE source = $1 AND state <> 'open'
                  ORDER BY at DESC LIMIT 50))
          ORDER BY a.at DESC"
    ))
    .bind(source)
    .fetch_all(pool)
    .await
}

/// One load out of range of `source`, locked until the transaction ends.
pub async fn anomaly_for_update(
    tx: &mut Transaction<'_, Postgres>,
    source: &str,
    id: uuid::Uuid,
) -> Result<Option<(AnomalyRow, String)>, sqlx::Error> {
    let row: Option<AnomalyRow> = sqlx::query_as(&format!(
        "SELECT {ANOMALY_COLUMNS} FROM quality.load_anomalies a
           JOIN quality.load_observations o ON o.id = a.observation
          WHERE a.source = $1 AND a.id = $2 FOR UPDATE OF a"
    ))
    .bind(source)
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(row) = row else { return Ok(None) };
    let slot: String =
        sqlx::query_scalar("SELECT slot FROM quality.load_observations WHERE id = $1")
            .bind(row.observation)
            .fetch_one(&mut **tx)
            .await?;
    Ok(Some((row, slot)))
}

/// Marks a load out of range accepted or dismissed by `by`.
pub async fn decide(
    tx: &mut Transaction<'_, Postgres>,
    id: uuid::Uuid,
    (state, by, reason): (&str, &str, Option<&str>),
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE quality.load_anomalies
            SET state = $2, decided_by = $3, decided_at = now(), reason = $4 WHERE id = $1",
    )
    .bind(id)
    .bind(state)
    .bind(by)
    .bind(reason)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// How many loads out of range of the series are still open.
pub async fn open_count(pool: &PgPool, source: &str, table: &str) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT count(*) FROM quality.load_anomalies
          WHERE source = $1 AND source_table = $2 AND state = 'open'",
    )
    .bind(source)
    .bind(table)
    .fetch_one(pool)
    .await
}

/// Every series' newest load: what the metrics show after a restart.
pub async fn newest(pool: &PgPool) -> Result<Vec<(String, String, LoadRow)>, sqlx::Error> {
    let rows: Vec<TableLoad> = sqlx::query_as(&format!(
        "SELECT DISTINCT ON (source, source_table) source, source_table, {LOAD_COLUMNS}
           FROM quality.load_observations
          ORDER BY source, source_table, at DESC, id DESC"
    ))
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| (r.source, r.source_table, r.load))
        .collect())
}

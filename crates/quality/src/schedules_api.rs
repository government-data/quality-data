//! The schedules the orchestrator fires (decision 0090, rulings 92(a) and
//! 92(c)), with the core's machine token (audience `core`, ruling 97):
//! `GET /internal/quality/v1/schedules` lists every schedule's timing, and
//! `POST /internal/quality/v1/schedules/{id}/fires {fire_at}` answers the
//! chain's steps for that fire. A cut's fire opens the cut as the core's
//! scheduler did and answers `prepare` (with the mapping's columns'
//! fingerprint, so the orchestrator runs it only when they change),
//! `extract` and `evaluate`; a blocked cut answers no step. The answer is
//! kept, so the same fire always gets the same steps.

use axum::extract::{Path, State};
use axum::http::{header::AUTHORIZATION, HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use uuid::Uuid;

use crate::firing::{open_cut, CutRequest, Outcome};
use crate::mapping::Mapping;
use crate::run_report_api::RunReportServices;
use crate::run_rows_api::{internal, refused, Refusal};
use crate::schedule::{cut_date, ScheduleTrigger, Target};
use crate::schedule_store;

/// The most steps a fire answers (the orchestrator's limit).
pub const MAX_STEPS: usize = 16;

/// A schedule's timing, as the orchestrator fires it.
#[derive(Debug, Clone, Serialize)]
pub struct ScheduleTiming {
    pub id: Uuid,
    pub cron: String,
    pub timezone: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trigger: Option<ScheduleTrigger>,
    pub enabled: bool,
    /// The orchestrator's task it fires on (decision 0118); left out while
    /// the orchestrator took no declaration, or its task is not declared.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flow: Option<Value>,
}

#[derive(Debug, Serialize)]
pub struct Schedules {
    pub schedules: Vec<ScheduleTiming>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fire {
    pub fire_at: DateTime<Utc>,
}

/// A step's setup: run only when its fingerprint under `key` changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Setup {
    pub key: String,
    pub fingerprint: String,
}

/// One step of a fire's chain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    pub kind: String,
    pub parameters: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup: Option<Setup>,
    /// The engine that runs it when not the flow's (a files source's
    /// `convert`, by the quality module's converter: decision 0114).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Fired {
    pub steps: Vec<Step>,
    /// The chain's labels, shown with its runs in the orchestrator
    /// (decision 0118).
    #[serde(default, skip_serializing_if = "serde_json::Map::is_empty")]
    pub labels: serde_json::Map<String, Value>,
}

#[derive(Clone)]
struct Api {
    pool: PgPool,
    services: RunReportServices,
}

/// The two routes.
pub fn routes(pool: PgPool, services: RunReportServices) -> Router {
    Router::new()
        .route("/internal/quality/v1/schedules", get(list))
        .route("/internal/quality/v1/schedules/{id}/fires", post(fire))
        .with_state(Api { pool, services })
}

fn caller(api: &Api, headers: &HeaderMap) -> Result<(), Refusal> {
    headers
        .get(AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.strip_prefix("Bearer "))
        .and_then(|t| api.services.tokens.client(t))
        .map(|_| ())
        .ok_or_else(|| refused(StatusCode::UNAUTHORIZED, "unauthorized"))
}

async fn list(State(api): State<Api>, headers: HeaderMap) -> Result<Json<Schedules>, Refusal> {
    caller(&api, &headers)?;
    let topology = crate::orchestrator_flows::current();
    let schedules = schedule_store::list(&api.pool)
        .await
        .map_err(internal)?
        .into_iter()
        .map(|s| ScheduleTiming {
            flow: topology
                .as_ref()
                .and_then(|t| t.task_for_schedule(&s.spec.target))
                .map(|key| crate::orchestrator_flows::flow_ref(&key)),
            id: s.id,
            cron: s.spec.cron,
            timezone: s.spec.timezone,
            trigger: s.spec.trigger,
            enabled: s.spec.enabled,
        })
        .collect();
    Ok(Json(Schedules { schedules }))
}

/// A fire's chain's labels: a cut's dataset and day, or a job's kind and
/// what it names.
fn fire_labels(
    target: &Target,
    fire_at: DateTime<Utc>,
    timezone: &str,
) -> serde_json::Map<String, Value> {
    match target {
        Target::Cut { dataset, .. } => {
            let cut = cut_date(fire_at, timezone).map(|d| d.to_string()).ok();
            crate::orchestrator_flows::labels("cut", Some(dataset), &json!({ "cut": cut }))
        }
        Target::Job {
            kind,
            dataset,
            parameters,
        } => crate::orchestrator_flows::labels(kind, dataset.as_deref(), parameters),
    }
}

/// The fingerprint of a mapping's columns: the lower-case hex SHA-256 of
/// its source table and each field's column and type, in field order, and
/// whether a field is the entity's (silver then has the entity's key
/// columns: a role given later needs its tables prepared again).
pub fn columns_fingerprint(mapping: &Mapping) -> String {
    let mut text = String::new();
    if let Some(from) = &mapping.from {
        text.push_str(&format!("{}\t{}\n", from.value.source, from.value.table));
    }
    for (field, f) in &mapping.fields {
        text.push_str(&format!(
            "{field}\t{}\t{:?}\n",
            f.value.column, f.value.kind
        ));
    }
    if mapping.roles().contains(&crate::mapping::FieldRole::Entity) {
        text.push_str("entity\n");
    }
    // A derived field is a silver column prepare adds (decision 0114,
    // amendment of 2026-12-27, ruling 7); none, nothing written.
    for (field, d) in &mapping.derived {
        text.push_str(&format!("derived\t{field}\t{:?}\n", d.value.kind));
    }
    // Where prepare makes its tables (decision 0114, layers per bucket);
    // absent or `qd-lake`, nothing written: a platform dataset keeps the
    // fingerprint it had.
    if let Some(b) = mapping
        .bucket
        .as_deref()
        .filter(|b| *b != crate::layers_bucket::PLATFORM)
    {
        text.push_str(&format!("bucket\t{b}\n"));
    }
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

/// Why a schedule's fire of a cut of `dataset` is not answered yet (425:
/// kept due, the orchestrator asks again): the lake's writes pause, gold
/// is not installed, a files set has no new file, or a cut its rules read
/// is not done (`cut_order`).
async fn fire_waits(
    api: &Api,
    id: Uuid,
    dataset: &str,
    fire_at: chrono::DateTime<chrono::Utc>,
    timezone: &str,
) -> Result<(), Refusal> {
    if !crate::cut_order::may_wait(fire_at, chrono::Utc::now()) {
        return Ok(());
    }
    // The lake's writes pause (core decision 0110): a minute or two.
    if crate::lake_pause::paused() {
        tracing::debug!(schedule = %id, dataset, "its fire waits, the lake's writes pause");
        return Err(refused(StatusCode::TOO_EARLY, crate::lake_pause::CLASS));
    }
    // Gold not installed yet (a fresh install): its jobs would fail.
    if !crate::gold_install::installed(&api.pool)
        .await
        .map_err(internal)?
    {
        tracing::debug!(schedule = %id, dataset, "its fire waits for gold's install");
        return Err(refused(StatusCode::TOO_EARLY, "waits_for_gold"));
    }
    // A files source over a lake bucket not marked as a data bucket yet
    // (decision 0114, amendment of 2026-12-22): it waits, not fails.
    if let Some(source) = api.source_of(dataset).await {
        if crate::files_location::waiting(&source) {
            tracing::debug!(schedule = %id, dataset, source, "its fire waits for its data bucket");
            return Err(refused(StatusCode::TOO_EARLY, "waits_for_data_bucket"));
        }
    }
    // A files set with no new file since the dataset's last cut (decision
    // 0114, amendment of 2026-12-24): it waits for one, not fails.
    if let Some((source, table)) = api.files_table_of(dataset).await {
        if crate::files_events_subs::waits_for_file(&api.pool, &source, &table, dataset)
            .await
            .map_err(internal)?
        {
            tracing::debug!(schedule = %id, dataset, source, "its fire waits for a file");
            return Err(refused(StatusCode::TOO_EARLY, "waits_for_file"));
        }
    }
    let date = cut_date(fire_at, timezone)
        .map_err(|_| refused(StatusCode::UNPROCESSABLE_ENTITY, "timezone"))?;
    if let Some(other) = api.waits_for(dataset, date).await? {
        tracing::debug!(schedule = %id, dataset, other, "its fire waits for another cut");
        return Err((
            StatusCode::TOO_EARLY,
            Json(json!({ "error": "waits_for_reference", "of": other })),
        ));
    }
    Ok(())
}

/// A fire that waits (425) is noted for its cut's notification (what it
/// waits for); one answered is no longer waiting. A failed note is only
/// logged: the fire's answer does not depend on it.
async fn note_fire_wait(
    pool: &PgPool,
    dataset: &str,
    day: chrono::NaiveDate,
    fire_at: chrono::DateTime<chrono::Utc>,
    refusal: Option<&Refusal>,
) {
    let noted = match refusal {
        Some((status, body)) if *status == StatusCode::TOO_EARLY => {
            let reason = body.0["error"].as_str().unwrap_or("waits_for_reference");
            let subject = body.0["of"].as_str();
            let until = fire_at + chrono::Duration::hours(crate::cut_order::LONGEST_WAIT_HOURS);
            crate::notices::read::note_wait(pool, dataset, day, reason, subject, Some(until)).await
        }
        Some(_) => Ok(()),
        None => crate::notices::read::clear_wait(pool, dataset, day).await,
    };
    if let Err(e) = noted {
        tracing::warn!(dataset, "a fire's wait was not noted: {e}");
    }
}

async fn fire(
    State(api): State<Api>,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    Json(f): Json<Fire>,
) -> Result<Json<Fired>, Refusal> {
    caller(&api, &headers)?;
    let schedule = schedule_store::get(&api.pool, id)
        .await
        .map_err(internal)?
        .ok_or_else(|| refused(StatusCode::NOT_FOUND, "no_schedule"))?;
    let kept: Option<sqlx::types::Json<Fired>> = sqlx::query_scalar(
        "SELECT steps FROM quality.schedule_fires WHERE schedule = $1 AND fire_at = $2",
    )
    .bind(id)
    .bind(f.fire_at)
    .fetch_optional(&api.pool)
    .await
    .map_err(internal)?;
    if let Some(kept) = kept {
        return Ok(Json(kept.0));
    }
    if let Target::Cut { dataset, .. } = &schedule.spec.target {
        let day = cut_date(f.fire_at, &schedule.spec.timezone).ok();
        let waits = fire_waits(&api, id, dataset, f.fire_at, &schedule.spec.timezone).await;
        if let Some(day) = day {
            note_fire_wait(&api.pool, dataset, day, f.fire_at, waits.as_ref().err()).await;
        }
        waits?;
    }
    let mut tx = api.pool.begin().await.map_err(internal)?;
    let labels = fire_labels(&schedule.spec.target, f.fire_at, &schedule.spec.timezone);
    let steps = match &schedule.spec.target {
        Target::Cut { dataset, rerun } => {
            let date = cut_date(f.fire_at, &schedule.spec.timezone)
                .map_err(|_| refused(StatusCode::UNPROCESSABLE_ENTITY, "timezone"))?;
            let (mapping, domains) = api.mapping(dataset).await?;
            let request = CutRequest {
                dataset,
                date,
                rerun: *rerun,
                schedule: Some(id),
                requested_by: None,
                due_at: f.fire_at,
            };
            match open_cut(&mut tx, &request).await.map_err(internal)? {
                (Outcome::Blocked | Outcome::Skipped, _, _) => Vec::new(),
                _ => {
                    let mut steps = cut_steps(dataset, &date.to_string(), &mapping, domains);
                    before_extract(&api.pool, &mapping, &mut steps)
                        .await
                        .map_err(internal)?;
                    crate::prepare_check::check(&mapping, &mut steps).await;
                    steps
                }
            }
        }
        Target::Job {
            kind,
            dataset,
            parameters,
        } => {
            let mut p = parameters.clone();
            if let (Some(d), Some(o)) = (dataset, p.as_object_mut()) {
                o.insert("dataset".into(), json!(d));
            }
            vec![Step {
                kind: kind.clone(),
                parameters: p,
                setup: None,
                engine: None,
            }]
        }
    };
    let fired = Fired { steps, labels };
    let inserted = sqlx::query(
        "INSERT INTO quality.schedule_fires (schedule, fire_at, steps) VALUES ($1, $2, $3)
         ON CONFLICT DO NOTHING",
    )
    .bind(id)
    .bind(f.fire_at)
    .bind(sqlx::types::Json(&fired))
    .execute(&mut *tx)
    .await
    .map_err(internal)?
    .rows_affected();
    if inserted == 0 {
        // Another ask of the same fire won: its answer is the one.
        drop(tx);
        let kept: sqlx::types::Json<Fired> = sqlx::query_scalar(
            "SELECT steps FROM quality.schedule_fires WHERE schedule = $1 AND fire_at = $2",
        )
        .bind(id)
        .bind(f.fire_at)
        .fetch_one(&api.pool)
        .await
        .map_err(internal)?;
        return Ok(Json(kept.0));
    }
    tx.commit().await.map_err(internal)?;
    tracing::info!(schedule = %id, steps = fired.steps.len(), "schedule fired");
    Ok(Json(fired))
}

/// A cut's chain (decision 0090, point 2): its dataset's tables prepared
/// when the mapping's columns changed, then its extraction (a load whose id
/// is its run's, ruling 67), its silver derived from it, then its
/// evaluation. A dataset without silver (decision 0061, point 2) has no
/// derive: its evaluation reads bronze. A dataset whose rules check an
/// e-mail domain (`domains`, decision 0097) has its cut's domains checked
/// by DNS right before its evaluation. The owners' dataset (its mapping
/// marks the owners' e-mail, decision 0098 ruling 8) has its directory
/// read for the core by a step of its own, right before its evaluation.
pub fn cut_steps(dataset: &str, cut: &str, mapping: &Mapping, domains: bool) -> Vec<Step> {
    let of_cut = json!({ "dataset": dataset, "cut": cut });
    let step = |kind: &str| Step {
        kind: kind.into(),
        parameters: of_cut.clone(),
        setup: None,
        engine: None,
    };
    let mut steps = vec![Step {
        kind: "prepare".into(),
        parameters: json!({ "dataset": dataset }),
        setup: Some(Setup {
            key: format!("dataset:{dataset}"),
            fingerprint: columns_fingerprint(mapping),
        }),
        engine: None,
    }];
    // A source's fingerprint per day before an incremental extract that
    // takes corrections by it, or its change version before a `cdc` one
    // or an `upsert` by version (decision 0109).
    let fingerprint = mapping
        .incremental()
        .is_some_and(|i| i.corrections == crate::mapping::Corrections::Fingerprint);
    let versioned = mapping.keyed().is_some_and(|k| k.version.is_some());
    if fingerprint || versioned || mapping.strategy() == crate::mapping::LoadStrategy::Cdc {
        steps.push(step(crate::bundle::FINGERPRINT));
    }
    steps.push(step("extract"));
    if crate::layers::silver(mapping).is_some() {
        steps.push(step("derive"));
    }
    if domains {
        steps.push(step(crate::bundle::DOMAINS));
    }
    if crate::owner_links::is_directory(mapping) {
        steps.push(step(crate::bundle::DIRECTORY));
    }
    steps.push(step("evaluate"));
    debug_assert!(steps.len() <= MAX_STEPS);
    steps
}

/// Puts the steps the mapping's source kind runs before its extract (a
/// files source's `convert`, decision 0114 point 6) in `steps`, each by
/// the engine that runs it.
pub async fn before_extract(
    pool: &PgPool,
    mapping: &Mapping,
    steps: &mut Vec<Step>,
) -> Result<(), sqlx::Error> {
    let Some(from) = mapping.from.as_ref() else {
        return Ok(());
    };
    let driver = crate::source_store::driver_of(pool, &from.value.source).await?;
    let Some(kind) = driver.as_deref().and_then(crate::source_kind::kind) else {
        return Ok(());
    };
    // A files source has no change log nor version to read before (its
    // loads are by file, decision 0114 amended 2026-12-21).
    if kind.id() == crate::source::FILES.id {
        steps.retain(|s| s.kind != crate::bundle::FINGERPRINT);
    }
    let Some(at) = steps.iter().position(|s| s.kind == "extract") else {
        return Ok(());
    };
    for (i, k) in kind.before_extract().iter().enumerate() {
        steps.insert(
            at + i,
            Step {
                kind: (*k).to_owned(),
                parameters: steps[at + i].parameters.clone(),
                setup: None,
                engine: Some(crate::source_kind::CONVERTER_ENGINE.to_owned()),
            },
        );
    }
    Ok(())
}

impl Api {
    /// `dataset`'s mapping on the catalog's `main`, and whether its rules
    /// there check an e-mail domain.
    /// The dataset whose cut of `cut` `dataset`'s waits for, if any.
    async fn waits_for(
        &self,
        dataset: &str,
        cut: chrono::NaiveDate,
    ) -> Result<Option<String>, Refusal> {
        let Some(catalog) = self.services.catalog.as_deref() else {
            return Ok(None);
        };
        let Some(snapshot) = catalog.snapshot(dataset).await.map_err(internal)? else {
            return Ok(None);
        };
        crate::cut_order::waits_for(&self.pool, catalog, dataset, &snapshot, cut)
            .await
            .map_err(internal)
    }

    /// The source `dataset`'s mapping reads, if it reads one.
    async fn source_of(&self, dataset: &str) -> Option<String> {
        let catalog = self.services.catalog.as_deref()?;
        let snapshot = catalog.snapshot(dataset).await.ok()??;
        Some(Mapping::parse(&snapshot.mapping).ok()?.from?.value.source)
    }

    /// The source and table (`series.part`) `dataset` maps, when it reads
    /// a files source.
    async fn files_table_of(&self, dataset: &str) -> Option<(String, String)> {
        let catalog = self.services.catalog.as_deref()?;
        let snapshot = catalog.snapshot(dataset).await.ok()??;
        let from = Mapping::parse(&snapshot.mapping).ok()?.from?.value;
        let files: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM quality.sources WHERE name = $1 AND driver = $2)",
        )
        .bind(&from.source)
        .bind(crate::source::FILES.id)
        .fetch_one(&self.pool)
        .await
        .ok()?;
        files.then_some((from.source, from.table))
    }

    async fn mapping(&self, dataset: &str) -> Result<(Mapping, bool), Refusal> {
        let catalog =
            self.services.catalog.as_deref().ok_or_else(|| {
                refused(StatusCode::SERVICE_UNAVAILABLE, "catalog_not_configured")
            })?;
        let snapshot = catalog
            .snapshot(dataset)
            .await
            .map_err(internal)?
            .ok_or_else(|| refused(StatusCode::CONFLICT, "no_mapping"))?;
        let domains = crate::job_inputs::checks_domains(&snapshot);
        Mapping::parse(&snapshot.mapping)
            .map(|m| (m, domains))
            .map_err(|_| refused(StatusCode::CONFLICT, "mapping_invalid"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_derived_field_moves_the_fingerprint() {
        let a = Mapping::parse(
            "dataset: loans\nsource: loans\nfields:\n  Code: { column: code, type: text }\n",
        )
        .unwrap();
        let derived = Mapping::parse(
            "dataset: loans\nsource: loans\nfields:\n  Code: { column: code, type: text }\n\
             derived:\n  Big: { expr: upper(Code), type: text }\n",
        )
        .unwrap();
        // Silver gets a column for it: prepare runs again.
        assert_ne!(columns_fingerprint(&a), columns_fingerprint(&derived));
    }

    #[test]
    fn the_fingerprint_moves_with_the_columns_only() {
        let a = Mapping::parse(
            "dataset: loans\nsource: loans\nfields:\n  Code: { column: code, type: text }\n",
        )
        .unwrap();
        let b = Mapping::parse(
            "dataset: loans\nsource: loans\nfields:\n  Code: { column: code_2, type: text }\n",
        )
        .unwrap();
        assert_eq!(columns_fingerprint(&a), columns_fingerprint(&a.clone()));
        assert_ne!(columns_fingerprint(&a), columns_fingerprint(&b));
        assert_eq!(columns_fingerprint(&a).len(), 64);
        // The bucket where prepare makes the tables moves it; qd-lake named
        // keeps a platform dataset's (decision 0114, layers per bucket).
        let bucketed = |b: &str| {
            Mapping::parse(&format!(
                "dataset: loans\nsource: loans\nbucket: {b}\nfields:\n  Code: {{ column: code, type: text }}\n"
            ))
            .unwrap()
        };
        assert_ne!(
            columns_fingerprint(&a),
            columns_fingerprint(&bucketed("datos-a"))
        );
        assert_eq!(
            columns_fingerprint(&a),
            columns_fingerprint(&bucketed("qd-lake"))
        );
        let entity = Mapping::parse(
            "dataset: loans\nsource: loans\nfields:\n  Code: { column: code, type: text, roles: [entity] }\n",
        )
        .unwrap();
        assert_ne!(
            columns_fingerprint(&a),
            columns_fingerprint(&entity),
            "silver's key columns"
        );
        let steps = cut_steps("loans", "2026-10-31", &a, false);
        let kinds: Vec<&str> = steps.iter().map(|s| s.kind.as_str()).collect();
        assert_eq!(kinds, ["prepare", "extract", "derive", "evaluate"]);
        let setup = steps[0].setup.as_ref().unwrap();
        assert_eq!(setup.key, "dataset:loans");
        assert_eq!(setup.fingerprint, columns_fingerprint(&a));
        assert_eq!(
            steps[1].parameters,
            json!({"dataset": "loans", "cut": "2026-10-31"})
        );
        // Decision 0109: an incremental load taking corrections by
        // fingerprint reads the source's days first.
        let printed = Mapping::parse(
            "dataset: tx\nsource: tx\nfrom: { source: sqlserver, table: dbo.tx, \
             window: { field: Day, days: 30 }, \
             load: { strategy: incremental, corrections: fingerprint } }\nfields:\n  \
             Day: { column: fecha, type: date }\n",
        )
        .unwrap();
        let kinds: Vec<String> = cut_steps("tx", "2026-12-07", &printed, false)
            .into_iter()
            .map(|s| s.kind)
            .collect();
        assert_eq!(
            kinds,
            ["prepare", "fingerprint", "extract", "derive", "evaluate"]
        );
        // A `cdc` load reads the source's change version first.
        let cdc = Mapping::parse(
            "dataset: tx\nsource: tx\nkey: [Id]\nfrom: { source: sqlserver, table: dbo.tx, \
             load: { strategy: cdc } }\nfields:\n  Id: { column: id, type: number }\n",
        )
        .unwrap();
        let kinds: Vec<String> = cut_steps("tx", "2026-12-07", &cdc, false)
            .into_iter()
            .map(|s| s.kind)
            .collect();
        assert_eq!(kinds[1], "fingerprint");
        // Read from bronze (decision 0061, point 2): no silver to derive.
        let bronze_only = Mapping::parse(
            "dataset: loans\nsource: loans\nfields:\n  cut: { column: code, type: text }\n",
        )
        .unwrap();
        let kinds: Vec<String> = cut_steps("loans", "2026-10-31", &bronze_only, false)
            .into_iter()
            .map(|s| s.kind)
            .collect();
        assert_eq!(kinds, ["prepare", "extract", "evaluate"]);
        // Rules that check an e-mail domain (decision 0097): right before
        // the evaluate.
        let kinds: Vec<String> = cut_steps("loans", "2026-10-31", &a, true)
            .into_iter()
            .map(|s| s.kind)
            .collect();
        assert_eq!(
            kinds,
            ["prepare", "extract", "derive", "domains", "evaluate"]
        );
        // The owners' dataset (decision 0098, ruling 8): its directory
        // read by a step of its own, right before the evaluate.
        let owners = Mapping::parse(
            "dataset: owners\nsource: owners\nkey: [Code]\nfields:\n  \
             Code: { column: code, type: text }\n  \
             Mail: { column: mail, type: text, roles: [owner_email] }\n",
        )
        .unwrap();
        let kinds: Vec<String> = cut_steps("owners", "2026-10-31", &owners, false)
            .into_iter()
            .map(|s| s.kind)
            .collect();
        assert_eq!(
            kinds,
            ["prepare", "extract", "derive", "directory", "evaluate"]
        );
    }
}

//! The job grants route (decision 0090, point 7.2; step 18): `engine-trino`'s
//! rules merge asks the core, with its machine token, for the job users'
//! neutral grants, filled from each dataset's mapping on the catalog's
//! `main` (the source it is extracted from) and its approved rules' references,
//! and, with the platform's IAM, the people's grants beside them (decision
//! 0089, step 5: [`crate::people_grants`]). Names and account ids only.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use axum::{
    extract::State,
    http::{header::AUTHORIZATION, HeaderMap, StatusCode},
    routing::get,
    Json, Router,
};
use serde::Serialize;

use crate::catalog::Catalog;
use contracts::Grantees;

use sqlx::PgPool;

use crate::job_grants::{
    catalog_grants, console_grants, is_name, job_grants, lookup_grants, ConsoleRun, DatasetJobs,
    Grant, LayerColumns,
};
use crate::layers;
use crate::machine_tokens::MachineTokens;
use crate::mapping::{FieldRole, Mapping};
use crate::owner_grants::{OwnerDataset, Owners};
use crate::people_grants::{people_grants, PEOPLE_GOLD};

/// The audience the rules merge asks its machine token for.
pub const AUDIENCE: &str = "core";

/// What the route answers.
#[derive(Debug, Serialize)]
pub struct JobGrants {
    pub grants: Vec<Grant>,
}

#[derive(Clone)]
struct GrantsApi {
    catalog: Arc<dyn Catalog>,
    tokens: Arc<dyn MachineTokens>,
    people: Option<Arc<dyn Grantees>>,
    /// Where the open console runs are read (ruling 84).
    consoles: Option<PgPool>,
}

/// The grants of the catalogs read by no dataset yet, so their listing's
/// user reads them: every saved source's own (a source just written, a
/// files source before its first part is mapped) and the databases
/// opened in the explorer (decision 0108).
async fn opened_catalogs(
    pool: &PgPool,
    datasets: &[DatasetJobs],
) -> Result<Vec<Grant>, (StatusCode, Json<serde_json::Value>)> {
    let read: BTreeSet<&str> = datasets
        .iter()
        .flat_map(|d| d.sources.iter().map(String::as_str))
        .collect();
    let opened: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM quality.sources UNION SELECT key FROM quality.source_catalogs
              ORDER BY 1",
    )
    .fetch_all(pool)
    .await
    .map_err(|e| {
        tracing::error!("job grants: the source's catalogs: {e}");
        refused(StatusCode::SERVICE_UNAVAILABLE, "unavailable")
    })?;
    let opened: Vec<String> = opened
        .into_iter()
        .filter(|k| !read.contains(k.as_str()))
        .collect();
    Ok(catalog_grants(&opened))
}

/// A dataset deleted for good keeps its job users until its gold rows are
/// gone: the removal runs as its rules user (decision 0113).
async fn with_pending(
    pool: &PgPool,
    datasets: &mut Vec<DatasetJobs>,
) -> Result<(), (StatusCode, Json<serde_json::Value>)> {
    let pending = crate::dataset_delete::gold_pending(pool)
        .await
        .map_err(|e| {
            tracing::error!("job grants: the deleted datasets: {e}");
            refused(StatusCode::SERVICE_UNAVAILABLE, "unavailable")
        })?;
    for dataset in pending {
        if !datasets.iter().any(|d| d.dataset == dataset) {
            datasets.push(DatasetJobs {
                dataset,
                sources: Vec::new(),
                references: Vec::new(),
                directory: false,
                table: None,
            });
        }
    }
    Ok(())
}

/// `GET /internal/quality/v1/job-grants`, the job users' grants only.
pub fn routes(catalog: Arc<dyn Catalog>, tokens: Arc<dyn MachineTokens>) -> Router {
    serve(GrantsApi {
        catalog,
        tokens,
        people: None,
        consoles: None,
    })
}

/// The same, with the people's grants after the job users' (decision 0089,
/// step 5, and its amendment): each person's gold rows of the datasets they
/// may view, and the silver of those whose personal data they may see.
pub fn routes_with_people(
    catalog: Arc<dyn Catalog>,
    tokens: Arc<dyn MachineTokens>,
    people: Arc<dyn Grantees>,
) -> Router {
    serve(GrantsApi {
        catalog,
        tokens,
        people: Some(people),
        consoles: None,
    })
}

/// The same, with each open console run's user after the people's
/// (decision 0090, ruling 84): its asker's datasets, read from `pool`.
pub fn routes_with_consoles(
    catalog: Arc<dyn Catalog>,
    tokens: Arc<dyn MachineTokens>,
    people: Option<Arc<dyn Grantees>>,
    pool: PgPool,
) -> Router {
    serve(GrantsApi {
        catalog,
        tokens,
        people,
        consoles: Some(pool),
    })
}

/// The runs of `kind` (console statements, entity lookups) queued or
/// running within their lease's hour, with the datasets their ask
/// recorded.
async fn open_runs(pool: &PgPool, kind: &str) -> Result<Vec<ConsoleRun>, sqlx::Error> {
    type Row = (
        uuid::Uuid,
        Option<serde_json::Value>,
        Option<serde_json::Value>,
    );
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT id, parameters->'datasets', parameters->'personal' FROM quality.jobs
          WHERE kind = $1 AND state NOT IN ('done', 'failed')
            AND created_at > now() - interval '1 hour'",
    )
    .bind(kind)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, datasets, personal)| ConsoleRun {
            target: format!("r{}", id.simple()),
            datasets: datasets
                .and_then(|d| serde_json::from_value(d).ok())
                .unwrap_or_default(),
            // A run asked before the asker's personal datasets were
            // recorded sees none whole.
            personal: personal
                .and_then(|d| serde_json::from_value(d).ok())
                .unwrap_or_default(),
        })
        .collect())
}

fn serve(api: GrantsApi) -> Router {
    Router::new()
        .route("/internal/quality/v1/job-grants", get(grants_of))
        .with_state(api)
}

fn refused(status: StatusCode, class: &str) -> (StatusCode, Json<serde_json::Value>) {
    (status, Json(serde_json::json!({ "error": class })))
}

async fn grants_of(
    State(api): State<GrantsApi>,
    headers: HeaderMap,
) -> Result<Json<JobGrants>, (StatusCode, Json<serde_json::Value>)> {
    headers
        .get(AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.strip_prefix("Bearer "))
        .and_then(|t| api.tokens.client(t))
        .ok_or_else(|| refused(StatusCode::UNAUTHORIZED, "unauthorized"))?;
    let unavailable = |e: String| {
        tracing::error!("job grants: the catalog: {e}");
        refused(StatusCode::SERVICE_UNAVAILABLE, "catalog_unavailable")
    };
    let mut datasets = Vec::new();
    // The datasets with a silver table (decision 0089's amendment).
    let mut silver = Vec::new();
    let mut owners = Owners::default();
    // Each dataset's mapping, for its console masks' columns.
    let mut mappings: BTreeMap<String, Mapping> = BTreeMap::new();
    for m in api.catalog.mappings().await.map_err(unavailable)? {
        let Ok(mut mapping) = Mapping::parse(&m.yaml) else {
            tracing::warn!(dataset = m.dataset, "job grants: a mapping does not parse");
            continue;
        };
        let snapshot = api
            .catalog
            .snapshot(&m.dataset)
            .await
            .map_err(unavailable)?;
        linked_owner(&mut mapping, snapshot.as_ref());
        let references: BTreeSet<String> = snapshot
            .iter()
            .flat_map(|s| s.rules.iter())
            .filter_map(|r| quality_rules::parse(&r.yaml).ok())
            .flat_map(|f| f.references.into_values().map(|r| r.dataset.value))
            .filter(|d| *d != m.dataset)
            .collect();
        if layers::silver(&mapping).is_some() {
            silver.push(m.dataset.clone());
        }
        if let Some(d) = owner_dataset(&m.dataset, &mapping) {
            owners.datasets.push(d);
        }
        // A dataset reading another database of its source's server reads
        // that database's catalog, by its key (decision 0108).
        let mut sources = Vec::new();
        if let Some(f) = mapping.from.as_ref() {
            let key = match &api.consoles {
                Some(pool) => {
                    crate::source_catalog::key_of(pool, &f.value.source, f.value.database(), false)
                        .await
                        .map_err(|e| {
                            tracing::error!("job grants: the source's catalogs: {e}");
                            refused(StatusCode::SERVICE_UNAVAILABLE, "unavailable")
                        })?
                }
                None => Some(f.value.source.clone()),
            };
            sources.extend(key);
        }
        mappings.insert(m.dataset.clone(), mapping.clone());
        datasets.push(DatasetJobs {
            dataset: m.dataset,
            sources,
            references: references.into_iter().collect(),
            directory: crate::owner_links::is_directory(&mapping),
            table: Some(mapping.source.value),
        });
    }
    if let Some(pool) = &api.consoles {
        with_pending(pool, &mut datasets).await?;
    }
    let mut grants = job_grants(&datasets);
    // The sources and databases not read by any dataset yet, to list them.
    if let Some(pool) = &api.consoles {
        grants.extend(opened_catalogs(pool, &datasets).await?);
    }
    if let Some(people) = &api.people {
        let names: Vec<String> = datasets.iter().map(|d| d.dataset.clone()).collect();
        if let Some(pool) = &api.consoles {
            linked(pool, &mut owners).await.map_err(|e| {
                tracing::error!("job grants: the owner links: {e}");
                refused(StatusCode::SERVICE_UNAVAILABLE, "unavailable")
            })?;
        }
        let theirs = people_grants(people.as_ref(), &names, &silver, &owners)
            .await
            .map_err(|e| {
                tracing::error!("job grants: the people's: {e}");
                refused(StatusCode::SERVICE_UNAVAILABLE, "iam_unavailable")
            })?;
        grants.extend(theirs);
    }
    if let Some(pool) = &api.consoles {
        grants.extend(run_grants(pool, &mappings).await?);
        grants = placed(pool, grants).await?;
    } else {
        // No datasets' buckets known: every grant on `qd-lake`'s catalogs.
        grants = crate::layers_bucket::place_grants(grants, &Default::default(), &[]);
    }
    Ok(Json(JobGrants { grants }))
}

/// Every grant moved to its dataset's bucket's catalogs, `qd-lake`'s
/// included, and the ones not tied to a dataset given on every bucket's
/// catalogs (decision 0114, layers per bucket; core decision 0112's
/// amendment: no grant on an unnamed catalog;
/// [`crate::layers_bucket::place_grants`]).
async fn placed(
    pool: &PgPool,
    grants: Vec<Grant>,
) -> Result<Vec<Grant>, (StatusCode, Json<serde_json::Value>)> {
    let failed = |e: sqlx::Error| {
        tracing::error!("job grants: the datasets' buckets: {e}");
        refused(StatusCode::SERVICE_UNAVAILABLE, "unavailable")
    };
    let datasets = crate::dataset_buckets::catalogs(pool)
        .await
        .map_err(failed)?;
    let buckets: Vec<crate::layers_bucket::Catalogs> = crate::gold_install::installed_layers(pool)
        .await
        .map_err(failed)?
        .iter()
        .filter_map(|b| crate::layers_bucket::Catalogs::of(Some(b)))
        .collect();
    Ok(crate::layers_bucket::place_grants(
        grants, &datasets, &buckets,
    ))
}

/// The open console runs' and entity lookups' users' grants (rulings 84
/// and 102), the console's masks with them.
async fn run_grants(
    pool: &PgPool,
    mappings: &BTreeMap<String, Mapping>,
) -> Result<Vec<Grant>, (StatusCode, Json<serde_json::Value>)> {
    let read_at = chrono::Utc::now();
    let failed = |e: sqlx::Error| {
        tracing::error!("job grants: the open runs: {e}");
        refused(StatusCode::SERVICE_UNAVAILABLE, "unavailable")
    };
    let consoles = open_runs(pool, "query").await.map_err(failed)?;
    let columns = masked_columns(pool, &consoles, mappings)
        .await
        .map_err(|e| {
            tracing::error!("job grants: the console's columns: {e}");
            refused(StatusCode::SERVICE_UNAVAILABLE, "unavailable")
        })?;
    let mut grants = console_grants(&consoles, PEOPLE_GOLD, &columns);
    // Entity lookups (ruling 102), `entity_key` jobs.
    let lookups = open_runs(pool, "entity_key").await.map_err(failed)?;
    grants.extend(lookup_grants(&lookups));
    crate::rules_freshness::served(read_at);
    Ok(grants)
}

/// The bronze and silver columns of every dataset an open console run reads
/// without its asker seeing its personal data, to mask them (the ruling of
/// 2026-12-20); only those, so that no run asks nothing. A dataset with no
/// mapping on `main` is left out: its layers are not granted.
async fn masked_columns(
    pool: &PgPool,
    runs: &[ConsoleRun],
    mappings: &BTreeMap<String, Mapping>,
) -> Result<BTreeMap<String, LayerColumns>, String> {
    let wanted: BTreeSet<&String> = runs
        .iter()
        .flat_map(|r| r.datasets.iter().filter(|d| !r.personal.contains(d)))
        .collect();
    let mut out = BTreeMap::new();
    for d in wanted {
        let Some(mapping) = mappings.get(d) else {
            continue;
        };
        let bronze = crate::job_inputs::bronze_columns(pool, d)
            .await
            .map_err(|e| format!("{e:?}"))?;
        let silver = crate::job_inputs::silver_columns(pool, d)
            .await
            .map_err(|e| format!("{e:?}"))?;
        out.insert(d.clone(), LayerColumns::of(mapping, &bronze, &silver));
    }
    Ok(out)
}

/// `mapping` with its owner field as its global rules link it (decision
/// 0112, ruling 10).
fn linked_owner(mapping: &mut Mapping, snapshot: Option<&crate::catalog::CatalogSnapshot>) {
    if let Some(s) = snapshot {
        let files = s.rules.iter().map(|r| (r.file.as_str(), r.yaml.as_str()));
        crate::owners_dashboard::apply(mapping, crate::owners_dashboard::global_rules(files));
    }
}

/// A dataset with owners' rows (decision 0098): a client dataset, with
/// its silver table and owner column when the rules merge can name them,
/// or the owners' own.
fn owner_dataset(dataset: &str, mapping: &Mapping) -> Option<OwnerDataset> {
    let has = |role: FieldRole| {
        mapping
            .fields
            .iter()
            .find(|(_, f)| f.value.roles.contains(&role))
            .map(|(name, _)| name.to_lowercase())
    };
    if let Some(column) = mapping.owner_field().map(str::to_lowercase) {
        let silver = layers::silver(mapping)
            .map(|(_, table)| (table.to_lowercase(), column))
            .filter(|(t, c)| is_name(t) && is_name(c));
        return Some(OwnerDataset {
            dataset: dataset.into(),
            silver,
        });
    }
    (has(FieldRole::OwnerGroup).is_some() || has(FieldRole::OwnerEmail).is_some()).then(|| {
        OwnerDataset {
            dataset: dataset.into(),
            silver: None,
        }
    })
}

/// The people's owner links, the supervisors' groups and the groups'
/// codes, from the core's store.
async fn linked(pool: &PgPool, owners: &mut Owners) -> Result<(), sqlx::Error> {
    owners.links = crate::owner_links::links(pool)
        .await?
        .into_iter()
        .filter_map(|(account, l)| Some((account, l.owner?)))
        .collect();
    owners.groups = crate::owner_links::supervised_groups(pool).await?;
    owners.group_codes = crate::owner_links::codes_of_groups(pool).await?;
    owners.delegated = crate::owner_delegations::live(pool).await?;
    Ok(())
}

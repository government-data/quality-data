//! Publishing a new table from the form (decision 0111, points 3 and 4):
//! the server proposes again from its own catalog with the choices, keeps
//! what was accepted, writes the files with `quality-map-writer`, checks
//! them, and publishes. The mapping always goes on `main`
//! (`quality:ManageDatasets`); the rules and measures too when the person
//! also holds `quality:ApproveRules` on `catalog/<d>`, otherwise `main`
//! gets the global rules' skeleton and a draft holds them. The first cut is
//! opened either way.

use std::collections::BTreeMap;

use axum::http::StatusCode;
use contracts::{AuditEntry, Caller, Change};
use quality_map_writer::{Change as Edit, DatasetFiles};
use quality_rules::model::GLOBAL_FILE;
use serde::Serialize;
use sqlx::PgPool;
use utoipa::ToSchema;
use uuid::Uuid;

use super::choices::{accepted, options, Choices};
use super::{sample, Refused};
use crate::draft_api::{DraftCatalog, FilesEdit, APPROVE, MANAGE};
use crate::job_map::Drafts;
use crate::proposal::{self, Patterns};

/// Where a publish writes and what it reads.
#[derive(Clone, Copy)]
pub struct Ports<'a> {
    pub pool: &'a PgPool,
    pub drafts: &'a dyn Drafts,
    pub catalog: &'a dyn DraftCatalog,
    pub patterns: &'a Patterns,
}

impl std::fmt::Debug for Ports<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Ports").finish_non_exhaustive()
    }
}

/// What a publish did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct PublishOut {
    pub dataset: String,
    /// `live`: rules and measures on `main`; `draft`: on the draft `draft`.
    pub rules: String,
    /// The draft's id, when the rules wait for approval.
    pub draft: Option<String>,
    /// The fields written and the validations proposed.
    pub fields: usize,
    pub validations: usize,
}

/// The changes after the accepted proposal: descriptions and the
/// dashboard switch.
fn more(c: &Choices, fields: &BTreeMap<String, String>) -> Vec<Edit> {
    let mut out: Vec<Edit> = c
        .columns
        .iter()
        .filter_map(|x| {
            let text = x.description.as_ref().filter(|d| !d.trim().is_empty())?;
            Some(Edit::Describe {
                field: fields.get(&x.column)?.clone(),
                text: Some(text.trim().to_string()),
            })
        })
        .collect();
    if !c.dashboard {
        out.push(Edit::SetDashboard(false));
    }
    // Every bucket by its name, `qd-lake` too (core decision 0112's
    // amendment of 2026-12-23): the mapping says where its layers are.
    if let Some(b) = c.bucket.as_deref() {
        out.push(Edit::SetBucket(Some(b.to_string())));
    }
    out
}

/// The global rules with the owners' dashboard linked to `field`, through
/// the directory's reference (`crate::owners_dashboard::with_link`).
/// Refused `owners_field_not_registered` unless `field` (or its source
/// column in the written `mapping`) is one of the names the directory
/// registers for an owner code's field (`owners.code_fields`; none
/// registered, none may).
async fn linked(
    catalog: &dyn DraftCatalog,
    dataset: &str,
    globals: &str,
    (field, mapping): (&str, &str),
) -> Result<String, Refused> {
    let column = crate::mapping::Mapping::parse(mapping)
        .ok()
        .and_then(|m| m.fields.get(field).map(|f| f.value.column.clone()));
    let directory = super::owners::directory(catalog).await?;
    let Some(super::owners::Directory {
        dataset: directory,
        key,
        code_fields,
    }) = directory
    else {
        return Err(Refused::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "no_owners_directory",
        ));
    };
    if !crate::mapping::code_field_registered(&code_fields, field, column.as_deref()) {
        return Err(super::owners::not_registered(field, &code_fields));
    }
    let asked = crate::owners_dashboard::Asked {
        directory: &directory,
        key: &key,
        field,
        reference: None,
    };
    crate::owners_dashboard::with_link(dataset, Some(globals), Some(asked))
        .map_err(|why| Refused::new(StatusCode::UNPROCESSABLE_ENTITY, "owners_link").with(why))
}

/// Writes the files `files` of the new dataset `dataset`: everything on
/// `main` when `live`; otherwise the mapping and the skeleton there and
/// the rules on a new draft (its id).
async fn land(
    ports: Ports<'_>,
    caller: &Caller,
    dataset: &str,
    files: &DatasetFiles,
    live: bool,
) -> Result<Option<String>, Refused> {
    let unavailable = |e: String| {
        tracing::error!("map form: catalog: {e}");
        Refused::new(
            StatusCode::SERVICE_UNAVAILABLE,
            crate::refusal::catalog_code(&e),
        )
    };
    // The skeleton, formatted as the rules are (decision 0117).
    let skeleton = [(
        GLOBAL_FILE.to_string(),
        crate::rules_format::formatted(&quality_map_writer::global_skeleton(dataset)),
    )];
    let all: Vec<(String, String)> = files.rules.clone().into_iter().collect();
    let on_main: &[(String, String)] = if live { &all } else { &skeleton };
    let written = ports
        .drafts
        .publish(dataset, &files.mapping, on_main)
        .await
        .map_err(unavailable)?;
    if written.is_none() {
        return Err(Refused::new(StatusCode::CONFLICT, "dataset_exists"));
    }
    if live {
        return Ok(None);
    }
    let id = Uuid::new_v4().to_string();
    let branch = crate::draft_api::branch(dataset, &id)
        .map_err(|crate::draft_api::Refused(code, error)| Refused::new(code, error))?;
    let author = format!("{0} <{0}@accounts.invalid>", caller.account);
    let message = format!("catalog: rules of the new dataset {dataset}");
    let changes: Vec<(String, Option<String>)> =
        all.into_iter().map(|(f, y)| (f, Some(y))).collect();
    let edit = FilesEdit {
        branch: &branch,
        dataset,
        files: &changes,
        mapping: None,
        author: &author,
        message: &message,
    };
    ports.catalog.save_files(&edit).await.map_err(unavailable)?;
    Ok(Some(id))
}

/// Publishes the map `job` with the person's `choices`.
pub async fn publish(
    ports: Ports<'_>,
    caller: &Caller,
    job: Uuid,
    choices: &Choices,
) -> Result<PublishOut, Refused> {
    let internal = |e: sqlx::Error| {
        tracing::error!("map form: {e}");
        Refused::new(StatusCode::INTERNAL_SERVER_ERROR, "internal")
    };
    let kept = sample::of(ports.pool, job)
        .await
        .map_err(internal)?
        .ok_or(Refused::new(StatusCode::NOT_FOUND, "not_sampled"))?;
    let dataset = kept.dataset.clone();
    if !caller.can(MANAGE, &format!("dataset/{dataset}")) {
        return Err(Refused::new(StatusCode::FORBIDDEN, "forbidden"));
    }
    if kept.published {
        return Err(Refused::new(StatusCode::CONFLICT, "published"));
    }
    // A key's parts are distinct (decision 0111), and a chosen key is
    // published only once its check ended (the user's ruling of 2026-12-28).
    super::key_check::repeated_in(&choices.key)?;
    super::key_check::publishable(ports.pool, job, &choices.key).await?;
    let catalog = crate::form_documents::catalog(ports.pool)
        .await
        .map_err(internal)?;
    let proposed = proposal::proposed(&kept.profile, &catalog, &options(choices));
    let fields: BTreeMap<String, String> = proposed
        .columns
        .iter()
        .map(|c| (c.column.clone(), c.field.clone()))
        .collect();
    let accepted = accepted(proposed, choices, &catalog).map_err(|e| {
        let r = Refused::new(StatusCode::UNPROCESSABLE_ENTITY, e.reason());
        match e.name() {
            Some(n) => r.with(n),
            None => r,
        }
    })?;
    let patterns = Patterns::of_job(&kept.parameters);
    let mut files = proposal::written(
        &dataset,
        &kept.profile,
        &accepted,
        &more(choices, &fields),
        (&catalog, &patterns),
    )
    .map_err(|e| Refused::new(StatusCode::UNPROCESSABLE_ENTITY, "write").with(&e.to_string()))?;
    if let Some(field) = &choices.owners_field {
        let globals = files.rules.get(GLOBAL_FILE).cloned().unwrap_or_default();
        let with = linked(ports.catalog, &dataset, &globals, (field, &files.mapping)).await?;
        files.rules.insert(GLOBAL_FILE.to_string(), with);
    }
    if let Some(load) = choices.load.as_deref().filter(|l| *l != "snapshot") {
        files.mapping = with_load(ports.pool, &files.mapping, load).await?;
    }
    // Written formatted, then checked (decision 0117).
    for text in files.rules.values_mut() {
        *text = crate::rules_format::formatted(text);
    }
    let errors = super::check::errors(&files.mapping, &files.rules);
    if !errors.is_empty() {
        return Err(Refused::new(StatusCode::UNPROCESSABLE_ENTITY, "lint").with_all(errors));
    }
    // Where its layers go (decision 0114, layers per bucket): a bucket
    // marked for layers, its files source's own, never another than where
    // a dataset of that name lives.
    if let Ok(mapping) = crate::mapping::Mapping::parse(&files.mapping) {
        if let Err(e) = crate::dataset_buckets::may_map(ports.pool, &mapping)
            .await
            .map_err(internal)?
        {
            let status = match e {
                crate::layers_bucket::BucketRefused::Fixed => StatusCode::CONFLICT,
                _ => StatusCode::UNPROCESSABLE_ENTITY,
            };
            return Err(Refused::new(status, e.code()));
        }
    }
    if !sample::published(ports.pool, job).await.map_err(internal)? {
        return Err(Refused::new(StatusCode::CONFLICT, "published"));
    }
    let live = caller.can(APPROVE, &format!("catalog/{dataset}"));
    let draft = match land(ports, caller, &dataset, &files, live).await {
        Ok(draft) => draft,
        Err(r) => {
            let _ = sample::unpublished(ports.pool, job).await;
            return Err(r);
        }
    };
    crate::job_map::first_cut(ports.pool, &dataset, kept.requested_by.as_deref())
        .await
        .map_err(internal)?;
    audit(caller, &dataset, draft.as_deref()).await?;
    Ok(PublishOut {
        dataset,
        rules: if live { "live" } else { "draft" }.into(),
        draft,
        fields: accepted.columns.len(),
        validations: accepted.columns.iter().map(|c| c.validations.len()).sum(),
    })
}

/// The written mapping with its load (decision 0109), a files source's
/// `incremental` with no window.
async fn with_load(pool: &sqlx::PgPool, mapping: &str, load: &str) -> Result<String, Refused> {
    let files = match crate::mapping::Mapping::parse(mapping)
        .ok()
        .and_then(|m| m.from)
    {
        Some(from) => crate::files_api::is_files_source(pool, &from.value.source)
            .await
            .unwrap_or(false),
        None => false,
    };
    let body = crate::load_api::LoadBody {
        strategy: load.to_string(),
        ..Default::default()
    };
    crate::load_api::with_load_of(mapping, &body, files)
        .map_err(|why| Refused::new(StatusCode::UNPROCESSABLE_ENTITY, "load").with(why))
}

/// One entry for the mapping, and one for the rules: live or the draft.
async fn audit(caller: &Caller, dataset: &str, draft: Option<&str>) -> Result<(), Refused> {
    let mapping = AuditEntry {
        action: MANAGE,
        resource: format!("dataset/{dataset}"),
        change: Change::Created,
    };
    let rules = match draft {
        None => AuditEntry {
            action: APPROVE,
            resource: format!("catalog/{dataset}"),
            change: Change::Created,
        },
        Some(id) => AuditEntry {
            action: crate::edit_api::EDIT,
            resource: format!("catalog/{dataset}/draft/{id}"),
            change: Change::Created,
        },
    };
    for entry in [mapping, rules] {
        if let Err(e) = caller.audit(entry).await {
            tracing::error!("map form: audit: {e}");
            return Err(Refused::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "audit_unavailable",
            ));
        }
    }
    Ok(())
}

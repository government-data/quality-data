//! One save of the form on a mapped dataset (decision 0111, points 3 and
//! 4): `main` must not have moved since the form opened (`stale`); what is
//! governed, a locked type and a field in use are refused; the changes are
//! written by `quality-map-writer`, checked, then saved: the mapping on
//! `main`; rules and measures on `main` too with `quality:ApproveRules`,
//! else as a draft. A field removed with rules naming it goes in one commit
//! (`main` never holds a rule naming a missing field), so it needs
//! `quality:ApproveRules` (`rules_use_field`).

use std::collections::BTreeMap;

use axum::http::StatusCode;
use contracts::{AuditEntry, Caller, Change};
use quality_map_writer::{DatasetFiles, RuleContext};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use utoipa::ToSchema;
use uuid::Uuid;

use super::changes::{translate, ChangeIn, Known, Touches};
use super::read::Current;
use super::{current, field_use, listed, proposals, type_locked};
use crate::draft_api::{DraftCatalog, FilesEdit, APPROVE, MANAGE};
use crate::edit_api::EDIT;
use crate::map_form::Refused;
use crate::proposal::{Patterns, RULES_LANGUAGE};
use crate::rules_api::MAIN;

/// `POST /quality/datasets/{d}/map-form`'s body.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SaveBody {
    /// `main`'s commit the form read.
    pub expected: String,
    pub changes: Vec<ChangeIn>,
}

/// What a save did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct SaveOut {
    /// `main`'s commit after it, when it wrote there.
    pub commit: Option<String>,
    /// The draft's id, when rules or measures wait for approval.
    pub draft: Option<String>,
    pub mapping_changed: bool,
    pub rules_changed: Vec<String>,
    /// The dashboard switch, when it changed.
    pub dashboard: Option<bool>,
}

/// Who may save `changes` on `dataset`.
fn allowed(caller: &Caller, dataset: &str, changes: &[ChangeIn]) -> Result<(), Refused> {
    let manage = caller.can(MANAGE, &format!("dataset/{dataset}"));
    let rules = caller.can(EDIT, &format!("catalog/{dataset}"))
        || caller.can(APPROVE, &format!("catalog/{dataset}"));
    let ok = changes.iter().all(|c| match c.touches() {
        Touches::Rules => rules,
        Touches::Mapping | Touches::Dashboard => manage,
        Touches::Both => manage && rules,
    });
    if ok {
        Ok(())
    } else {
        Err(Refused::new(StatusCode::FORBIDDEN, "forbidden"))
    }
}

/// Refuses what is governed by the entity's scripts, a type locked by a
/// done cut, and a field in use.
async fn guarded(
    ports: (&PgPool, &dyn DraftCatalog),
    caller: &Caller,
    cur: &Current,
    changes: &[ChangeIn],
) -> Result<(), Refused> {
    let (pool, catalog) = ports;
    let internal = |e: sqlx::Error| {
        tracing::error!("map form: {e}");
        Refused::new(StatusCode::INTERNAL_SERVER_ERROR, "internal")
    };
    let governed = crate::form_documents::governed(pool)
        .await
        .map_err(internal)?
        .of(&cur.dataset);
    let locked = type_locked(pool, &cur.dataset).await.map_err(internal)?;
    for c in changes {
        match c {
            ChangeIn::SetRoles { field, roles } => {
                let before: Vec<&str> = cur
                    .mapping
                    .fields
                    .get(field)
                    .map(|f| f.value.roles.iter().map(|r| r.name()).collect())
                    .unwrap_or_default();
                let moved = governed
                    .roles
                    .iter()
                    .find(|g| before.contains(&g.as_str()) != roles.iter().any(|r| r == *g));
                if let Some(role) = moved {
                    return Err(Refused::new(StatusCode::CONFLICT, "governed").with(role));
                }
            }
            ChangeIn::AddCell { .. } | ChangeIn::RemoveCell { .. } if governed.measures => {
                return Err(Refused::new(StatusCode::CONFLICT, "governed").with("measures"));
            }
            ChangeIn::SetType { field, .. } if locked => {
                return Err(Refused::new(StatusCode::CONFLICT, "type_locked").with(field));
            }
            ChangeIn::RemoveField { field } => {
                let others = others(catalog, &cur.dataset).await?;
                let blockers = field_use::blockers(&cur.dataset, &cur.mapping, field, &others);
                if !blockers.is_empty() {
                    return Err(
                        Refused::new(StatusCode::CONFLICT, "field_in_use").with_all(blockers)
                    );
                }
                let own = field_use::own_uses(&cur.parsed, field);
                if !own.is_empty() && !caller.can(APPROVE, &format!("catalog/{}", cur.dataset)) {
                    return Err(
                        Refused::new(StatusCode::FORBIDDEN, "rules_use_field").with_all(own)
                    );
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Every other dataset's rules files on `main`, parsed, by `dataset/file`.
async fn others(
    catalog: &dyn DraftCatalog,
    dataset: &str,
) -> Result<BTreeMap<String, quality_rules::model::RulesFile>, Refused> {
    let unavailable = |e: String| {
        tracing::error!("map form: catalog: {e}");
        Refused::new(
            StatusCode::SERVICE_UNAVAILABLE,
            crate::refusal::catalog_code(&e),
        )
    };
    let all = catalog
        .mappings()
        .await
        .map_err(unavailable)?
        .unwrap_or_default();
    let mut out = BTreeMap::new();
    for m in all.into_iter().filter(|m| m.dataset != dataset) {
        let Some(files) = catalog.read(MAIN, &m.dataset).await.map_err(unavailable)? else {
            continue;
        };
        for (file, yaml) in files.rules {
            if let Ok(parsed) = quality_rules::model::parse(&yaml) {
                out.insert(format!("{}/{file}", m.dataset), parsed);
            }
        }
    }
    Ok(out)
}

/// The rules files that differ between `before` and `after`, each with its
/// new text (`None`: removed).
fn changed(
    before: &BTreeMap<String, String>,
    after: &BTreeMap<String, String>,
) -> Vec<(String, Option<String>)> {
    let mut out: Vec<(String, Option<String>)> = after
        .iter()
        .filter(|(f, y)| before.get(*f) != Some(*y))
        .map(|(f, y)| (f.clone(), Some(y.clone())))
        .collect();
    out.extend(
        before
            .keys()
            .filter(|f| !after.contains_key(*f))
            .map(|f| (f.clone(), None)),
    );
    out
}

/// Saves `body` on `dataset`.
pub async fn save(
    (pool, catalog, patterns): (&PgPool, &dyn DraftCatalog, &Patterns),
    caller: &Caller,
    dataset: &str,
    body: &SaveBody,
) -> Result<SaveOut, Refused> {
    let internal = |e: sqlx::Error| {
        tracing::error!("map form: {e}");
        Refused::new(StatusCode::INTERNAL_SERVER_ERROR, "internal")
    };
    allowed(caller, dataset, &body.changes)?;
    let cur = current(catalog, dataset).await?;
    if cur.commit != body.expected {
        return Err(Refused::new(StatusCode::CONFLICT, "stale"));
    }
    guarded((pool, catalog), caller, &cur, &body.changes).await?;
    let dims = crate::form_documents::catalog(pool)
        .await
        .map_err(internal)?;
    let columns = listed(pool, &cur.mapping).await.map_err(internal)?;
    let p = proposals(&cur, &columns, &dims);
    let date = super::read::timeliness_date(cur.measures());
    let known = Known {
        catalog: &dims,
        fields: &p.fields,
        columns: &p.columns,
        timeliness_date: date.as_deref(),
    };
    let mut edits = Vec::new();
    for c in &body.changes {
        let mut e = translate(c, &known).map_err(|u| {
            Refused::new(StatusCode::UNPROCESSABLE_ENTITY, "unknown_name").with(&u.0)
        })?;
        edits.append(&mut e);
    }
    let texts = patterns.texts();
    let ctx = RuleContext {
        catalog: &dims,
        language: RULES_LANGUAGE,
        patterns: &texts,
    };
    let before = DatasetFiles {
        mapping: cur.mapping_text.clone(),
        rules: cur.rules.clone(),
    };
    let after = quality_map_writer::apply(dataset, &before, &edits, ctx).map_err(|e| {
        Refused::new(StatusCode::UNPROCESSABLE_ENTITY, "write").with(&e.to_string())
    })?;
    let old = super::super::check::errors(&before.mapping, &before.rules);
    let new: Vec<String> = super::super::check::errors(&after.mapping, &after.rules)
        .into_iter()
        .filter(|e| !old.contains(e))
        .collect();
    if !new.is_empty() {
        return Err(Refused::new(StatusCode::UNPROCESSABLE_ENTITY, "lint").with_all(new));
    }
    let out = write(catalog, caller, &cur, &after, &body.changes).await?;
    audit(caller, dataset, &out).await?;
    // Any save of the switch, changed or not, has gold written again as
    // the mapping now says (a repeated save repairs a row gold lost).
    if body
        .changes
        .iter()
        .any(|c| matches!(c, ChangeIn::SetDashboard { .. }))
    {
        crate::map_form::dashboard::sync(pool, dataset)
            .await
            .map_err(internal)?;
    }
    Ok(out)
}

/// Writes `after`: see the module's documentation.
async fn write(
    catalog: &dyn DraftCatalog,
    caller: &Caller,
    cur: &Current,
    after: &DatasetFiles,
    changes: &[ChangeIn],
) -> Result<SaveOut, Refused> {
    let dataset = cur.dataset.as_str();
    let unavailable = |e: String| {
        tracing::error!("map form: catalog: {e}");
        Refused::new(
            StatusCode::SERVICE_UNAVAILABLE,
            crate::refusal::catalog_code(&e),
        )
    };
    let mapping_changed = after.mapping != cur.mapping_text;
    let rules = changed(&cur.rules, &after.rules);
    let live = caller.can(APPROVE, &format!("catalog/{dataset}"));
    let author = format!("{0} <{0}@accounts.invalid>", caller.account);
    let message = format!("catalog: map form on {dataset}");
    let none: Vec<(String, Option<String>)> = Vec::new();
    let on_main: &[(String, Option<String>)] = if live { &rules } else { &none };
    let mut commit = None;
    if mapping_changed || (live && !rules.is_empty()) {
        let edit = FilesEdit {
            branch: MAIN,
            dataset,
            files: on_main,
            mapping: mapping_changed.then_some(after.mapping.as_str()),
            author: &author,
            message: &message,
        };
        commit = Some(catalog.save_files(&edit).await.map_err(unavailable)?);
    }
    let mut draft = None;
    if !live && !rules.is_empty() {
        let id = Uuid::new_v4().to_string();
        let branch = crate::draft_api::branch(dataset, &id)
            .map_err(|crate::draft_api::Refused(code, error)| Refused::new(code, error))?;
        let edit = FilesEdit {
            branch: &branch,
            dataset,
            files: &rules,
            mapping: None,
            author: &author,
            message: &message,
        };
        catalog.save_files(&edit).await.map_err(unavailable)?;
        draft = Some(id);
    }
    let dashboard = changes.iter().rev().find_map(|c| match c {
        ChangeIn::SetDashboard { shown } if *shown != cur.mapping.dashboard_shown() => Some(*shown),
        _ => None,
    });
    Ok(SaveOut {
        commit,
        draft,
        mapping_changed,
        rules_changed: rules.into_iter().map(|(f, _)| f).collect(),
        dashboard,
    })
}

/// One entry for the mapping, one for rules live or the draft.
async fn audit(caller: &Caller, dataset: &str, out: &SaveOut) -> Result<(), Refused> {
    let mut entries = Vec::new();
    if out.mapping_changed {
        entries.push(AuditEntry {
            action: MANAGE,
            resource: format!("dataset/{dataset}"),
            change: Change::Changed,
        });
    }
    match &out.draft {
        Some(id) => entries.push(AuditEntry {
            action: EDIT,
            resource: format!("catalog/{dataset}/draft/{id}"),
            change: Change::Created,
        }),
        None if !out.rules_changed.is_empty() => entries.push(AuditEntry {
            action: APPROVE,
            resource: format!("catalog/{dataset}"),
            change: Change::Changed,
        }),
        None => {}
    }
    for entry in entries {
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

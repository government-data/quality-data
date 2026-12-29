//! Going back on a staged release (core decision 0114): an open stage's
//! conflicts chosen or the stage abandoned, the newest loaded stage undone,
//! items set aside and back. `config/upstream` is put back as it was
//! before the stage, so what is undone or abandoned is pending again for
//! this release and the next.

use std::collections::BTreeSet;

use serde_json::{json, Value};

use super::flow::{author, Choice, FlowError, ReleaseCatalog, UPSTREAM};
use super::stages::{context, open, settle, stage_version};
use super::{Conflict, ReleaseStore};

/// `config/upstream` back as it was at `commit` (the commit before a
/// stage); nothing when it was never made. While the branch is still at
/// this release's last commit it is moved back, so `main`'s next merge
/// reads the release's changes again (written over instead, a merge would
/// take the stage's commit as its base and keep `main`'s text as undone);
/// elsewhere (a newer release wrote it) the old files are written over.
async fn upstream_back(
    catalog: &dyn ReleaseCatalog,
    store: &ReleaseStore,
    version: &str,
    commit: Option<&str>,
    message: &str,
) -> Result<(), FlowError> {
    let Some(commit) = commit else {
        return Ok(());
    };
    let last = store.get(version).await?.and_then(|r| r.upstream_commit);
    if let Some(last) = last {
        if catalog.upstream_reset(commit, &last).await? {
            store.upstream_moved(version, commit).await?;
            return Ok(());
        }
    }
    let snapshot = catalog.snapshot(commit).await?;
    catalog
        .write_upstream_snapshot(&snapshot, &author(version), message)
        .await?;
    Ok(())
}

/// The open stage of `version`, if any, abandoned: its draft discarded and
/// `config/upstream` put back (a newer release supersedes the release).
pub async fn abandon_open(
    catalog: &dyn ReleaseCatalog,
    store: &ReleaseStore,
    version: &str,
    by: &str,
) -> Result<(), FlowError> {
    let stages = store.stages(version).await?;
    let Some(stage) = stages.iter().find(|s| s.state == "conflicts") else {
        return Ok(());
    };
    catalog.discard(&stage_version(version, stage.n)).await?;
    let msg = format!("configuration {version} stage {} abandoned", stage.n);
    upstream_back(
        catalog,
        store,
        version,
        stage.upstream_before.as_deref(),
        &msg,
    )
    .await?;
    store.close_stage(version, stage.n, "abandoned", by).await?;
    Ok(())
}

/// A person abandons the open stage.
pub async fn abandon(
    catalog: &dyn ReleaseCatalog,
    store: &ReleaseStore,
    version: &str,
    account: &str,
) -> Result<Value, FlowError> {
    let c = context(catalog, store, version).await?;
    let n = open(&c).ok_or(FlowError::Refused("no_open_stage"))?.n;
    abandon_open(catalog, store, version, account).await?;
    Ok(json!({ "state": "abandoned", "stage": n }))
}

/// One conflict of the open stage chosen: the installation's file, the
/// release's, or a text of one's own. The conflicts still open.
pub async fn resolve(
    catalog: &dyn ReleaseCatalog,
    store: &ReleaseStore,
    version: &str,
    (dataset, file): (&str, &str),
    choice: Choice,
    account: &str,
) -> Result<Vec<Conflict>, FlowError> {
    let c = context(catalog, store, version).await?;
    let stage = open(&c).ok_or(FlowError::Refused("no_open_stage"))?.clone();
    if !stage
        .conflicts
        .iter()
        .any(|x| x.dataset == dataset && x.file == file)
    {
        return Err(FlowError::Refused("no_conflict"));
    }
    let text_on = |reference: &'static str| async move {
        let files = catalog.files_at(reference, dataset).await?;
        Ok::<_, FlowError>(files.and_then(|(mapping, rules)| {
            if file == "mapping" {
                Some(mapping)
            } else {
                rules.into_iter().find(|(f, _)| f == file).map(|(_, y)| y)
            }
        }))
    };
    let body = match choice {
        Choice::Local => text_on("main").await?,
        Choice::Release => text_on(UPSTREAM).await?,
        Choice::Edit(body) => body,
    };
    let by = format!("{account} <{account}@accounts.invalid>");
    let sv = stage_version(version, stage.n);
    catalog
        .resolve(&sv, dataset, file, body.as_deref(), &by)
        .await?
        .ok_or(FlowError::Refused("not_found"))?;
    let left: Vec<Conflict> = stage
        .conflicts
        .into_iter()
        .filter(|x| !(x.dataset == dataset && x.file == file))
        .collect();
    store
        .set_stage(version, stage.n, "conflicts", &left, None)
        .await?;
    Ok(left)
}

/// The newest loaded stage undone: its catalog files back as `main` had
/// them before it (one forward commit), `config/upstream` back, the
/// campaigns it made deleted while still drafts, its schedules deleted (or
/// disabled once they made cuts), its items pending again. Sources
/// declared, documents, layouts and dashboards stay (the page says so).
pub async fn undo(
    catalog: &dyn ReleaseCatalog,
    store: &ReleaseStore,
    version: &str,
    account: &str,
) -> Result<Value, FlowError> {
    let c = context(catalog, store, version).await?;
    if !matches!(c.record.state.as_str(), "staged" | "applied") {
        return Err(FlowError::Refused("not_staged"));
    }
    if open(&c).is_some() {
        return Err(FlowError::Refused("stage_open"));
    }
    let stage = c
        .stages
        .iter()
        .rev()
        .find(|s| s.state == "loaded")
        .ok_or(FlowError::Refused("nothing_to_undo"))?
        .clone();
    let by = format!("{account} <{account}@accounts.invalid>");
    let sv = stage_version(version, stage.n);
    let mut main = None;
    if let Some(landed) = &stage.main_commit {
        main = catalog.restore(&sv, landed, &by).await?;
    }
    let msg = format!("configuration {version} stage {} undone", stage.n);
    upstream_back(
        catalog,
        store,
        version,
        stage.upstream_before.as_deref(),
        &msg,
    )
    .await?;
    let mut kept = Vec::new();
    for id in &stage.items {
        if let Some(name) = id.strip_prefix("campaign:") {
            if !drop_campaign(store, &c, name).await? {
                kept.push(id.clone());
            }
        } else if let Some(name) = id.strip_prefix("schedule:") {
            if !drop_schedule(store, name).await? {
                kept.push(id.clone());
            }
        } else if !(id.starts_with("dataset:") || id.starts_with("rules:")) {
            kept.push(id.clone());
        }
    }
    store.unmark(version, &stage.items).await?;
    store
        .close_stage(version, stage.n, "undone", account)
        .await?;
    let c = context(catalog, store, version).await?;
    let state = settle(store, &c, &BTreeSet::new(), &BTreeSet::new()).await?;
    if let Some(m) = &main {
        store.staged_state(version, state, None, Some(m)).await?;
    }
    Ok(
        json!({ "state": "undone", "stage": stage.n, "main_commit": main,
               "release": state, "kept": kept }),
    )
}

/// The campaign the release names `name` deleted if it is still a draft;
/// whether it went (or was not there).
async fn drop_campaign(
    store: &ReleaseStore,
    c: &super::stages::Context,
    name: &str,
) -> Result<bool, FlowError> {
    let Some(file) = c.s.extras.campaigns.iter().find(|x| x.name == name) else {
        return Ok(true);
    };
    let shown = super::extras::parsed_campaign(file).map_or(name.to_string(), |p| p.name);
    let id: Option<uuid::Uuid> =
        sqlx::query_scalar("SELECT id FROM quality.campaigns WHERE lower(name) = lower($1)")
            .bind(&shown)
            .fetch_optional(store.pool())
            .await?;
    let Some(id) = id else {
        return Ok(true);
    };
    let mut tx = store.pool().begin().await?;
    match crate::campaigns::store::delete(&mut tx, id).await {
        Ok(()) => {
            tx.commit().await?;
            Ok(true)
        }
        Err(crate::campaigns::store::StoreError::Database(e)) => Err(e.into()),
        Err(_) => Ok(false),
    }
}

/// The release's schedule `name` deleted, or disabled once it made cuts;
/// whether it went.
async fn drop_schedule(store: &ReleaseStore, name: &str) -> Result<bool, FlowError> {
    let id: Option<uuid::Uuid> =
        sqlx::query_scalar("SELECT id FROM quality.schedules WHERE release_name = $1")
            .bind(name)
            .fetch_optional(store.pool())
            .await?;
    let Some(id) = id else {
        return Ok(true);
    };
    match crate::schedule_store::delete(store.pool(), id).await? {
        crate::schedule_store::Deleted::HasCuts => {
            sqlx::query("UPDATE quality.schedules SET enabled = false WHERE id = $1")
                .bind(id)
                .execute(store.pool())
                .await?;
            Ok(false)
        }
        _ => Ok(true),
    }
}

/// Items set aside ("No cargar"), or back to pending; the release's state
/// after.
pub async fn set_aside(
    catalog: &dyn ReleaseCatalog,
    store: &ReleaseStore,
    version: &str,
    chosen: &BTreeSet<String>,
    aside: bool,
    account: &str,
) -> Result<Value, FlowError> {
    let c = context(catalog, store, version).await?;
    if !matches!(c.record.state.as_str(), "staged" | "applied") {
        return Err(FlowError::Refused("not_staged"));
    }
    let list: Vec<String> = chosen.iter().cloned().collect();
    if aside {
        if chosen.iter().any(|i| c.loaded.contains(i)) {
            return Err(FlowError::Refused("not_pending"));
        }
        store
            .mark(version, &list, "set_aside", None, account)
            .await?;
    } else {
        if chosen.iter().any(|i| !c.set_aside.contains(i)) {
            return Err(FlowError::Refused("not_set_aside"));
        }
        store.unmark(version, &list).await?;
    }
    let c = context(catalog, store, version).await?;
    let state = settle(store, &c, &BTreeSet::new(), &BTreeSet::new()).await?;
    Ok(json!({ "release": state }))
}

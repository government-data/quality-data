//! A configuration release loaded in stages from Settings (core decision
//! 0114, the user's rulings of 2026-12-28): received whole and kept
//! (`staged`), then each stage a person's choice of items, checked
//! (needs, the one compile check), written on `config/upstream` (only what
//! the stage loads: ruling 1, B) and merged into `main` through a draft of
//! its own (`config/release-<version>-s<n>`), whose conflicts are chosen as
//! a release's. Sources declared, documents, layouts, campaigns, schedules
//! and the dashboards' import follow the stage. The release is `applied`
//! once every item is loaded or set aside.

use std::collections::BTreeSet;

use serde_json::{json, Value};

use super::flow::{author, bucket_moved, FlowError, Landing, ReleaseCatalog, UPSTREAM};
use super::stage_items::{self as items, Existing, Files, Snapshot};
use super::stages_store::Stage;
use super::{check_compiles, declare, Record, ReleaseStore, Submission};

/// The draft and the tag names of stage `n` of `version`.
pub fn stage_version(version: &str, n: i32) -> String {
    format!("{version}-s{n}")
}

/// A release received to be staged: kept whole, nothing written; older
/// drafts and staged releases superseded.
pub(super) async fn receive(
    catalog: &dyn ReleaseCatalog,
    store: &ReleaseStore,
    s: &Submission,
    new: bool,
) -> Result<Value, FlowError> {
    if new {
        store.insert(s, "staged", None).await?;
    }
    let body = serde_json::to_value(s).map_err(|e| FlowError::Unavailable(e.to_string()))?;
    store.keep_contents(&s.version, &body).await?;
    for older in store.supersede_others(&s.version).await? {
        catalog.discard(&older).await?;
        abandon_open(catalog, store, &older, "configuration").await?;
    }
    let missing = super::flow::missing_sources(store, s).await?;
    Ok(json!({ "version": s.version, "state": "staged", "missing_sources": missing }))
}

/// What a stage reads: the release, `main`'s files of its datasets,
/// `config/upstream`, what exists here, the items marked.
pub(super) struct Context {
    pub record: Record,
    pub s: Submission,
    pub main: Snapshot,
    pub upstream: Snapshot,
    pub existing: Existing,
    pub loaded: BTreeSet<String>,
    pub set_aside: BTreeSet<String>,
    pub stages: Vec<Stage>,
}

pub(super) async fn context(
    catalog: &dyn ReleaseCatalog,
    store: &ReleaseStore,
    version: &str,
) -> Result<Context, FlowError> {
    let record = store
        .get(version)
        .await?
        .ok_or(FlowError::Refused("not_found"))?;
    let s = store
        .contents(version)
        .await?
        .ok_or(FlowError::Refused("not_staged"))?;
    let mut main = Snapshot::default();
    for d in &s.datasets {
        if let Some((mapping, rules)) = catalog.files_at("main", &d.dataset).await? {
            main.datasets.insert(
                d.dataset.clone(),
                Files {
                    mapping,
                    rules: rules.into_iter().collect(),
                },
            );
        }
    }
    let upstream = catalog.snapshot(UPSTREAM).await?;
    let mut sources: BTreeSet<String> = store.saved_sources().await?.into_iter().collect();
    sources.extend(store.declared_names().await?);
    let (campaigns, schedules) = store.made_extras().await?;
    let existing = Existing {
        main_datasets: catalog
            .mappings()
            .await?
            .into_iter()
            .map(|m| m.dataset)
            .collect(),
        sources,
        campaigns: campaigns.into_iter().collect(),
        schedules: schedules.into_iter().collect(),
    };
    let marks = store.marks(version).await?;
    let pick = |state: &str| {
        marks
            .iter()
            .filter(|(_, m)| m.state == state)
            .map(|(i, _)| i.clone())
            .collect()
    };
    Ok(Context {
        loaded: pick("loaded"),
        set_aside: pick("set_aside"),
        stages: store.stages(version).await?,
        record,
        s,
        main,
        upstream,
        existing,
    })
}

/// The page's view of a staged release: its items with their marks, its
/// stages, its seed steps.
pub async fn view(
    catalog: &dyn ReleaseCatalog,
    store: &ReleaseStore,
    version: &str,
) -> Result<Value, FlowError> {
    let c = context(catalog, store, version).await?;
    let marks = store.marks(version).await?;
    let list: Vec<Value> = items::items(&c.s, &c.main, &c.upstream, &c.existing)
        .into_iter()
        .map(|i| {
            let mark = marks.get(&i.id);
            json!({ "item": i, "mark": mark })
        })
        .collect();
    Ok(json!({
        "release": c.record,
        "items": list,
        "stages": c.stages,
        "seed": c.s.seed,
        "sources": items::source_names(&c.s),
    }))
}

/// The chosen items checked against the release: known, still pending.
fn chosen_ok(c: &Context, chosen: &BTreeSet<String>) -> Result<(), FlowError> {
    if chosen.is_empty() {
        return Err(FlowError::Refused("nothing_chosen"));
    }
    let known: BTreeSet<String> = items::items(&c.s, &c.main, &c.upstream, &c.existing)
        .into_iter()
        .map(|i| i.id)
        .collect();
    if chosen.iter().any(|i| !known.contains(i)) {
        return Err(FlowError::Refused("unknown_item"));
    }
    if chosen
        .iter()
        .any(|i| c.loaded.contains(i) || c.set_aside.contains(i))
    {
        return Err(FlowError::Refused("not_pending"));
    }
    Ok(())
}

/// The release with only the stage's datasets, as `main` will hold them.
fn compiled(c: &Context, chosen: &BTreeSet<String>) -> Submission {
    let mut sub = c.s.clone();
    sub.datasets = items::touched_after(&c.main, &c.s, chosen);
    sub.sources = Vec::new();
    sub.extras = Default::default();
    sub.documents = Vec::new();
    sub.layouts = Vec::new();
    sub
}

/// Why a stage of `chosen` cannot load, as the page shows it; `None` when
/// it can.
async fn refusal(
    catalog: &dyn ReleaseCatalog,
    store: &ReleaseStore,
    c: &Context,
    chosen: &BTreeSet<String>,
) -> Result<Option<Value>, FlowError> {
    let missing = items::missing(&c.s, chosen, &c.loaded, &c.upstream, &c.existing);
    if !missing.is_empty() {
        return Ok(Some(json!({ "error": "needs", "missing": missing })));
    }
    let sub = compiled(c, chosen);
    if !sub.datasets.is_empty() {
        if let Err(r) = check_compiles(&sub, &catalog.mappings().await?) {
            return Ok(Some(json!({ "error": "uncompiled", "detail": r.reason })));
        }
        if let Some(why) = bucket_moved(store, &sub.datasets).await? {
            return Ok(Some(json!({ "error": "bucket_fixed", "detail": why })));
        }
    }
    Ok(None)
}

/// A dry run of a stage: what each chosen item changes (the installation's
/// text and the release's), and why it would be refused.
pub async fn plan(
    catalog: &dyn ReleaseCatalog,
    store: &ReleaseStore,
    version: &str,
    chosen: &BTreeSet<String>,
) -> Result<Value, FlowError> {
    let c = context(catalog, store, version).await?;
    chosen_ok(&c, chosen)?;
    let refused = refusal(catalog, store, &c, chosen).await?;
    let changes: Vec<Value> = chosen.iter().map(|id| change(&c, id)).collect();
    Ok(json!({ "version": version, "changes": changes, "refused": refused }))
}

/// One item's two texts: `before` (the installation's) and `after` (the
/// release's); `null` where there is none.
fn change(c: &Context, id: &str) -> Value {
    let (before, after): (Option<String>, Option<String>) =
        if let Some(d) = id.strip_prefix("dataset:") {
            let release = c.s.datasets.iter().find(|x| x.dataset == d);
            (
                c.main.datasets.get(d).map(|f| f.mapping.clone()),
                release.map(|x| x.mapping.clone()),
            )
        } else if let Some(rest) = id.strip_prefix("rules:") {
            let (d, f) = rest.split_once('/').unwrap_or((rest, ""));
            let release = c.s.datasets.iter().find(|x| x.dataset == d);
            (
                c.main.datasets.get(d).and_then(|x| x.rules.get(f).cloned()),
                release.and_then(|x| x.rules.iter().find(|r| r.file == f).map(|r| r.yaml.clone())),
            )
        } else if let Some(name) = id.strip_prefix("source:") {
            (
                None,
                c.s.sources
                    .iter()
                    .find(|x| x.name == name)
                    .map(|x| x.yaml.clone()),
            )
        } else if let Some(rest) = id.strip_prefix("layout:") {
            let (src, series) = rest.split_once('/').unwrap_or((rest, ""));
            let l =
                c.s.layouts
                    .iter()
                    .find(|l| l.source == src && l.series == series);
            (None, l.map(|l| l.yaml.clone()))
        } else if let Some(path) = id.strip_prefix("document:") {
            (
                None,
                c.s.documents
                    .iter()
                    .find(|d| d.path == path)
                    .map(|d| d.yaml.clone()),
            )
        } else if let Some(name) = id.strip_prefix("campaign:") {
            let x = c.s.extras.campaigns.iter().find(|x| x.name == name);
            (None, x.map(|x| x.yaml.clone()))
        } else if let Some(name) = id.strip_prefix("schedule:") {
            let x = c.s.extras.schedules.iter().find(|x| x.name == name);
            (None, x.map(|x| x.yaml.clone()))
        } else {
            (None, None)
        };
    json!({ "item": id, "before": before, "after": after })
}

/// The stage open on `version` (its conflicts not chosen yet), if any.
pub(super) fn open(c: &Context) -> Option<&Stage> {
    c.stages.iter().find(|s| s.state == "conflicts")
}

/// Loads a stage: checked, written on `config/upstream`, merged into
/// `main`; with conflicts it stays open (`conflicts`) until they are
/// chosen and [`finish`] is asked.
pub async fn load(
    catalog: &dyn ReleaseCatalog,
    store: &ReleaseStore,
    version: &str,
    chosen: &BTreeSet<String>,
    (account, request_id): (&str, Option<&str>),
) -> Result<Value, FlowError> {
    let c = context(catalog, store, version).await?;
    if c.record.state != "staged" {
        return Err(FlowError::Refused("not_staged"));
    }
    if open(&c).is_some() {
        return Err(FlowError::Refused("stage_open"));
    }
    chosen_ok(&c, chosen)?;
    if let Some(refused) = refusal(catalog, store, &c, chosen).await? {
        return Ok(json!({ "state": "refused", "refused": refused }));
    }
    let list: Vec<String> = chosen.iter().cloned().collect();
    let before = catalog.commit_of(UPSTREAM).await?;
    let n = store
        .open_stage(version, &list, before.as_deref(), account, request_id)
        .await?;
    match land(catalog, store, &c, n, chosen, account).await {
        Ok(v) => Ok(v),
        Err(e) => {
            // Nothing half done stays: the stage is abandoned (its draft
            // gone, `config/upstream` back), so another may be loaded.
            if let Err(again) =
                super::stages_undo::abandon_open(catalog, store, version, account).await
            {
                tracing::error!(
                    version,
                    stage = n,
                    "configuration stage: not abandoned after a failure: {again:?}"
                );
            }
            tracing::warn!(version, stage = n, "configuration stage: not loaded: {e:?}");
            Err(e)
        }
    }
}

/// A stage opened: its items on `config/upstream`, merged into `main` (or
/// left open with its conflicts), then finished.
async fn land(
    catalog: &dyn ReleaseCatalog,
    store: &ReleaseStore,
    c: &Context,
    n: i32,
    chosen: &BTreeSet<String>,
    account: &str,
) -> Result<Value, FlowError> {
    let version = c.record.version.as_str();
    let sv = stage_version(version, n);
    let mut main = None;
    if items::touches_catalog(chosen) {
        let up = items::upstream_after(&c.upstream, &c.s, chosen);
        let msg = format!("configuration {version} stage {n} by {account}");
        let up_commit = catalog
            .write_upstream_snapshot(&up, &author(version), &msg)
            .await?;
        store
            .staged_state(version, "staged", Some(&up_commit), None)
            .await?;
        if c.existing.main_datasets.is_empty() {
            match catalog
                .upstream_to_main(&sv, &author(version), &msg)
                .await?
            {
                Landing::Main(m) => main = Some(m),
                _ => {
                    return Err(FlowError::Unavailable(
                        "the stage did not land on main".into(),
                    ))
                }
            }
        } else {
            let (_, conflicts) = catalog.release_draft(&sv, &author(version), &msg).await?;
            if !conflicts.is_empty() {
                store
                    .set_stage(version, n, "conflicts", &conflicts, None)
                    .await?;
                return Ok(json!({ "state": "conflicts", "stage": n, "conflicts": conflicts }));
            }
            main = Some(merge(catalog, &sv, account, &msg).await?);
        }
    }
    finish_stage(store, c, n, chosen, main.as_deref(), account).await
}

/// The stage's draft merged into `main`; `stale` when `main` moved so the
/// merge conflicts now.
async fn merge(
    catalog: &dyn ReleaseCatalog,
    sv: &str,
    account: &str,
    msg: &str,
) -> Result<String, FlowError> {
    let by = format!("{account} <{account}@accounts.invalid>");
    match catalog.approve(sv, &by, msg).await? {
        Landing::Main(m) => Ok(m),
        Landing::Conflicts(_) => Err(FlowError::Refused("stale")),
        Landing::NotFound => Err(FlowError::Refused("not_found")),
    }
}

/// The open stage, its conflicts chosen, merged and finished.
pub async fn finish(
    catalog: &dyn ReleaseCatalog,
    store: &ReleaseStore,
    version: &str,
    account: &str,
) -> Result<Value, FlowError> {
    let c = context(catalog, store, version).await?;
    let stage = open(&c).ok_or(FlowError::Refused("no_open_stage"))?.clone();
    if stage.conflicts.iter().any(|x| !x.exported) {
        return Err(FlowError::Refused("conflicts_open"));
    }
    let sv = stage_version(version, stage.n);
    let msg = format!("configuration {version} stage {} by {account}", stage.n);
    let main = merge(catalog, &sv, account, &msg).await?;
    let chosen: BTreeSet<String> = stage.items.iter().cloned().collect();
    finish_stage(store, &c, stage.n, &chosen, Some(&main), account).await
}

/// What follows a stage's merge: sources declared, documents, layouts,
/// campaigns and schedules made, the dashboards asked; items marked.
async fn finish_stage(
    store: &ReleaseStore,
    c: &Context,
    n: i32,
    chosen: &BTreeSet<String>,
    main: Option<&str>,
    account: &str,
) -> Result<Value, FlowError> {
    let s = &c.s;
    let version = &s.version;
    let has = |id: String| chosen.contains(&id);
    let declared: Vec<_> = s
        .sources
        .iter()
        .filter(|x| has(format!("source:{}", x.name)))
        .filter_map(|x| declare(x).ok())
        .collect();
    store.declare(version, &declared).await?;
    let documents: Vec<_> = s
        .documents
        .iter()
        .filter(|d| has(format!("document:{}", d.path)))
        .cloned()
        .collect();
    store.documents(version, &documents).await?;
    let layouts_in: Vec<_> = s
        .layouts
        .iter()
        .filter(|l| has(format!("layout:{}/{}", l.source, l.series)))
        .cloned()
        .collect();
    let (layouts, _) = crate::files_layouts_release::of_release(version, &layouts_in);
    crate::files_layouts_declared::keep(store.pool(), version, &layouts).await?;
    let applied_layouts: Vec<String> =
        crate::files_layouts_declared::apply_logged(store.pool(), None)
            .await
            .into_iter()
            .map(|(resource, _)| resource)
            .collect();
    let extras = super::Extras {
        campaigns: s
            .extras
            .campaigns
            .iter()
            .filter(|x| has(format!("campaign:{}", x.name)))
            .cloned()
            .collect(),
        schedules: s
            .extras
            .schedules
            .iter()
            .filter(|x| has(format!("schedule:{}", x.name)))
            .cloned()
            .collect(),
    };
    let (campaigns, schedules) = store
        .make_extras(&extras, &author(version), chrono::Utc::now())
        .await?;
    if chosen.contains("dashboards") {
        store.request_dashboards(version).await?;
    }
    let list: Vec<String> = chosen.iter().cloned().collect();
    store
        .mark(version, &list, "loaded", Some(n), account)
        .await?;
    store.set_stage(version, n, "loaded", &[], main).await?;
    let state = settle(store, c, chosen, &BTreeSet::new()).await?;
    Ok(
        json!({ "state": "loaded", "stage": n, "main_commit": main, "release": state,
               "campaigns_made": campaigns, "schedules_made": schedules,
               "layouts": applied_layouts }),
    )
}

/// The release's state once `more` are loaded and `aside` set aside:
/// `applied` when no item is pending, else `staged`; written with
/// `config/upstream`'s commit.
pub(super) async fn settle(
    store: &ReleaseStore,
    c: &Context,
    more: &BTreeSet<String>,
    aside: &BTreeSet<String>,
) -> Result<&'static str, FlowError> {
    let pending = items::items(&c.s, &c.main, &c.upstream, &c.existing)
        .into_iter()
        .filter(|i| {
            !(c.loaded.contains(&i.id)
                || c.set_aside.contains(&i.id)
                || more.contains(&i.id)
                || aside.contains(&i.id))
        })
        .count();
    let state = if pending == 0 { "applied" } else { "staged" };
    let main = store
        .stages(&c.s.version)
        .await?
        .into_iter()
        .rev()
        .find_map(|s| s.main_commit);
    store
        .staged_state(&c.s.version, state, None, main.as_deref())
        .await?;
    Ok(state)
}

pub use super::stages_undo::{abandon, abandon_open, resolve, set_aside, undo};

//! A configuration release's steps in the core (decision 0096): received
//! from the agent, landed on `main` or as a draft, its conflicts chosen,
//! approved, discarded, restored, and `main` checked after an update.

use chrono::Utc;
use serde_json::{json, Value};

use super::{
    check_compiles, check_shape, declare, extras, sources, Conflict, DatasetIn, Declared, Extras,
    Record, ReleaseStore, RulesIn, Submission,
};
use crate::catalog::DatasetMapping;
use crate::rules_compile::compile_rules;

/// The branch only releases write, as the catalog names it.
pub const UPSTREAM: &str = "config/upstream";

/// Where a merge into `main` ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Landing {
    /// `main`'s commit after it.
    Main(String),
    /// `main` changed meanwhile and conflicts: nothing changed.
    Conflicts(Vec<String>),
    NotFound,
}

/// The catalog as the releases need it (Dolt, in the server).
#[async_trait::async_trait]
pub trait ReleaseCatalog: Send + Sync {
    /// Every mapping on `main`.
    async fn mappings(&self) -> Result<Vec<DatasetMapping>, String>;
    /// A dataset's mapping and rules on `reference` (`main`, a branch, a
    /// tag); `None` if it has no mapping there.
    async fn files_at(
        &self,
        reference: &str,
        dataset: &str,
    ) -> Result<Option<(String, Vec<(String, String)>)>, String>;
    /// A dataset's mapping and rules at a commit (an applied release's
    /// `upstream_commit`); by default as `files_at` reads a reference.
    async fn files_at_commit(
        &self,
        commit: &str,
        dataset: &str,
    ) -> Result<Option<(String, Vec<(String, String)>)>, String> {
        self.files_at(commit, dataset).await
    }
    /// A source's document (its `monitoring:`, decision 0115) at
    /// `reference` (`main`, a commit); `None` without one.
    async fn source_document_at(
        &self,
        _reference: &str,
        _source: &str,
    ) -> Result<Option<String>, String> {
        Ok(None)
    }
    /// The commit a branch is at; `None` if there is no such branch.
    async fn commit_of(&self, _reference: &str) -> Result<Option<String>, String> {
        Ok(None)
    }
    async fn write_upstream(
        &self,
        s: &Submission,
        author: &str,
        message: &str,
    ) -> Result<String, String>;
    /// Every dataset's files and every source's document at `reference`
    /// (a branch or a commit); empty without the reference (core decision
    /// 0114).
    async fn snapshot(&self, _reference: &str) -> Result<super::stage_items::Snapshot, String> {
        Ok(Default::default())
    }
    /// Writes `snapshot` on `config/upstream` as it is, one commit by
    /// `author` (none if nothing changed); its commit after.
    async fn write_upstream_snapshot(
        &self,
        _snapshot: &super::stage_items::Snapshot,
        _author: &str,
        _message: &str,
    ) -> Result<String, String> {
        Err("this catalog does not stage releases".into())
    }
    /// `config/upstream` moved back to `commit` when it is at `expected`;
    /// whether it moved (core decision 0114).
    async fn upstream_reset(&self, _commit: &str, _expected: &str) -> Result<bool, String> {
        Ok(false)
    }
    async fn upstream_to_main(
        &self,
        version: &str,
        author: &str,
        message: &str,
    ) -> Result<Landing, String>;
    async fn release_draft(
        &self,
        version: &str,
        author: &str,
        message: &str,
    ) -> Result<(String, Vec<Conflict>), String>;
    async fn resolve(
        &self,
        version: &str,
        dataset: &str,
        file: &str,
        body: Option<&str>,
        author: &str,
    ) -> Result<Option<String>, String>;
    async fn approve(&self, version: &str, author: &str, message: &str) -> Result<Landing, String>;
    async fn discard(&self, version: &str) -> Result<bool, String>;
    async fn restore(
        &self,
        version: &str,
        landed: &str,
        author: &str,
    ) -> Result<Option<String>, String>;
}

/// Why a step did not happen: a stable class for the caller, or the
/// catalog or the store unavailable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FlowError {
    /// `not_found`, `not_pending`, `conflicts_open`, `stale`, `not_applied`,
    /// `no_conflict`.
    Refused(&'static str),
    Unavailable(String),
}

impl From<sqlx::Error> for FlowError {
    fn from(e: sqlx::Error) -> Self {
        Self::Unavailable(e.to_string())
    }
}

impl From<String> for FlowError {
    fn from(e: String) -> Self {
        Self::Unavailable(e)
    }
}

/// The catalog's author for what releases write.
pub(super) fn author(version: &str) -> String {
    format!("Configuration {version} <configuration@government-data.invalid>")
}

/// The commit message of a release: version, tag, commit, repository.
fn message(s: &Submission) -> String {
    format!(
        "configuration {} ({} {}) from {}",
        s.version, s.source_tag, s.source_commit, s.repository
    )
}

/// The answer to the agent for a stored release.
pub fn answer(r: &Record) -> Value {
    json!({
        "version": r.version,
        "state": r.state,
        "main_commit": r.main_commit,
        "reason": r.reason,
        "conflicts": r.conflicts,
    })
}

/// The release against the installation: its rules compile with what is on
/// `main`, no dataset changes bucket, its campaigns and schedules are
/// well made. Why not, in words.
async fn checks(
    store: &ReleaseStore,
    s: &Submission,
    on_main: &[DatasetMapping],
) -> Result<Result<(), String>, FlowError> {
    let moved = bucket_moved(store, &s.datasets).await?;
    Ok(check_compiles(s, on_main)
        .map_err(|r| r.reason)
        .and_then(|()| moved.map_or(Ok(()), Err))
        .and_then(|()| {
            let mut datasets: Vec<&str> = s.datasets.iter().map(|d| d.dataset.as_str()).collect();
            datasets.extend(on_main.iter().map(|m| m.dataset.as_str()));
            extras::check(&s.extras, &datasets, Utc::now())
        }))
}

/// A dry run's answer: what would change, and what the release declares.
async fn checked_answer(
    catalog: &dyn ReleaseCatalog,
    s: &Submission,
    (missing, names, layouts): (&[String], &[&str], &[String]),
) -> Result<Value, FlowError> {
    let changes = changes(catalog, s).await?;
    Ok(
        json!({ "version": s.version, "state": "checked", "changes": changes,
               "missing_sources": missing, "declared_sources": names, "declared_layouts": layouts,
               "campaigns": s.extras.campaigns.iter().map(|c| &c.name).collect::<Vec<_>>(),
               "schedules": s.extras.schedules.iter().map(|c| &c.name).collect::<Vec<_>>() }),
    )
}

/// `PUT /updater/v1/configuration/{version}`: the release checked whole,
/// then landed (or, in a dry run, only checked). Again with the same bytes,
/// where it is; with other bytes, refused.
pub async fn receive(
    catalog: &dyn ReleaseCatalog,
    store: &ReleaseStore,
    version: &str,
    s: &Submission,
) -> Result<Value, FlowError> {
    let refused =
        |reason: String| json!({ "version": version, "state": "refused", "reason": reason });
    if let Err(r) = check_shape(s, version) {
        return Ok(refused(r.reason));
    }
    let existing = store.get(version).await?;
    if let Some(r) = &existing {
        if r.sha256 != s.sha256 {
            return Ok(refused(
                "other_bytes: this version was received with other bytes".into(),
            ));
        }
        if !s.dry_run && (r.state != "pending_approval" || r.upstream_commit.is_some()) {
            return Ok(answer(r));
        }
    }
    let on_main = catalog.mappings().await?;
    let missing = missing_sources(store, s).await?;
    let checked = checks(store, s, &on_main).await?;
    if let Err(reason) = checked {
        if !s.dry_run && existing.is_none() {
            store.insert(s, "refused", Some(&reason)).await?;
        }
        return Ok(refused(reason));
    }
    // Checked by check_shape: each declares.
    let declared: Vec<Declared> = s.sources.iter().filter_map(|d| declare(d).ok()).collect();
    let names: Vec<&str> = declared.iter().map(|d| d.name.as_str()).collect();
    let (layouts, layout_paths) = crate::files_layouts_release::of_release(version, &s.layouts);
    if s.staged && !s.dry_run {
        return super::stages::receive(catalog, store, s, existing.is_none()).await;
    }
    if s.dry_run {
        let listed = (
            missing.as_slice(),
            names.as_slice(),
            layout_paths.as_slice(),
        );
        return checked_answer(catalog, s, listed).await;
    }
    store.declare(version, &declared).await?;
    store.documents(version, &s.documents).await?;
    crate::files_layouts_declared::keep(store.pool(), version, &layouts).await?;
    if existing.is_none() {
        store.insert(s, "pending_approval", None).await?;
    }
    let base = if on_main.is_empty() {
        Default::default()
    } else {
        super::exported::before(catalog, s).await?
    };
    let upstream = catalog
        .write_upstream(s, &author(version), &message(s))
        .await?;
    let mut out = if on_main.is_empty() {
        match catalog
            .upstream_to_main(version, &author(version), &message(s))
            .await?
        {
            Landing::Main(main) => {
                store
                    .landed(version, "applied", &upstream, Some(&main), &[])
                    .await?;
                let (campaigns, schedules) = store
                    .make_extras(&s.extras, &author(version), Utc::now())
                    .await?;
                json!({ "version": version, "state": "applied", "main_commit": main,
                        "campaigns_made": campaigns, "schedules_made": schedules })
            }
            _ => {
                return Err(FlowError::Unavailable(
                    "the release did not land on main".into(),
                ))
            }
        }
    } else {
        for older in store.supersede_others(version).await? {
            catalog.discard(&older).await?;
            super::stages::abandon_open(catalog, store, &older, "configuration").await?;
        }
        let (_, mut conflicts) = catalog
            .release_draft(version, &author(version), &message(s))
            .await?;
        let notes = super::exported::notes(catalog, store, s, &base, &conflicts).await?;
        conflicts.extend(notes);
        store
            .landed(version, "pending_approval", &upstream, None, &conflicts)
            .await?;
        json!({ "version": version, "state": "pending_approval", "conflicts": conflicts })
    };
    out["missing_sources"] = json!(missing);
    out["declared_sources"] = json!(names);
    out["declared_layouts"] = json!(layout_paths);
    Ok(out)
}

/// The files of the release that differ from `main`, `dataset/file`.
async fn changes(catalog: &dyn ReleaseCatalog, s: &Submission) -> Result<Vec<String>, FlowError> {
    let mut out = Vec::new();
    for d in &s.datasets {
        let main = catalog.files_at("main", &d.dataset).await?;
        let (mapping, rules) = main.unwrap_or_default();
        if mapping != d.mapping {
            out.push(format!("{}/mapping", d.dataset));
        }
        for r in &d.rules {
            if !rules.iter().any(|(f, y)| *f == r.file && *y == r.yaml) {
                out.push(format!("{}/{}", d.dataset, r.file));
            }
        }
        for (f, _) in &rules {
            if !d.rules.iter().any(|r| r.file == *f) {
                out.push(format!("{}/{f}", d.dataset));
            }
        }
    }
    Ok(out)
}

/// The waiting draft `version`, or why not.
async fn pending(store: &ReleaseStore, version: &str) -> Result<Record, FlowError> {
    let r = store
        .get(version)
        .await?
        .ok_or(FlowError::Refused("not_found"))?;
    if r.state != "pending_approval" {
        return Err(FlowError::Refused("not_pending"));
    }
    Ok(r)
}

/// A steward's choice for a conflict: the installation's file, the
/// release's, or a text of their own (`None` deletes it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    Local,
    Release,
    Edit(Option<String>),
}

/// Resolves one conflict of a draft; the conflicts still open.
pub async fn resolve(
    catalog: &dyn ReleaseCatalog,
    store: &ReleaseStore,
    version: &str,
    (dataset, file): (&str, &str),
    choice: Choice,
    account: &str,
) -> Result<Vec<Conflict>, FlowError> {
    let r = pending(store, version).await?;
    if !r
        .conflicts
        .iter()
        .any(|c| c.dataset == dataset && c.file == file)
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
    catalog
        .resolve(version, dataset, file, body.as_deref(), &by)
        .await?
        .ok_or(FlowError::Refused("not_found"))?;
    let open: Vec<Conflict> = r
        .conflicts
        .into_iter()
        .filter(|c| !(c.dataset == dataset && c.file == file))
        .collect();
    store.set_conflicts(version, &open).await?;
    Ok(open)
}

/// Approves a draft whole: no conflict open, the draft compiled again
/// against `main` as it is now, then merged. `main`'s commit.
pub async fn approve(
    catalog: &dyn ReleaseCatalog,
    store: &ReleaseStore,
    version: &str,
    account: &str,
) -> Result<String, FlowError> {
    let r = pending(store, version).await?;
    if r.conflicts.iter().any(|c| !c.exported) {
        return Err(FlowError::Refused("conflicts_open"));
    }
    let draft = format!("config/release-{version}");
    let mut datasets = Vec::new();
    for d in &r.datasets {
        if let Some((mapping, rules)) = catalog.files_at(&draft, d).await? {
            datasets.push(DatasetIn {
                dataset: d.clone(),
                mapping,
                rules: rules
                    .into_iter()
                    .map(|(file, yaml)| RulesIn { file, yaml })
                    .collect(),
            });
        }
    }
    let s = Submission {
        version: r.version.clone(),
        source_tag: r.source_tag.clone(),
        source_commit: r.source_commit.clone(),
        repository: r.repository.clone(),
        sha256: r.sha256.clone(),
        operator: r.operator.clone(),
        dry_run: false,
        datasets,
        sources: Vec::new(),
        extras: Extras::default(),
        documents: Vec::new(),
        layouts: Vec::new(),
        staged: false,
        seed: Vec::new(),
        dashboards: 0,
    };
    if bucket_moved(store, &s.datasets).await?.is_some() {
        return Err(FlowError::Refused("bucket_fixed"));
    }
    if let Err(refusal) = check_compiles(&s, &catalog.mappings().await?) {
        return Err(FlowError::Unavailable(format!(
            "uncompiled: {}",
            refusal.reason
        )));
    }
    let by = format!("{account} <{account}@accounts.invalid>");
    let msg = format!("{} approved by {account}", message(&s));
    match catalog.approve(version, &by, &msg).await? {
        Landing::Main(main) => {
            store
                .decide(version, "applied", Some(&main), account)
                .await?;
            let extras = store.extras(version).await?;
            store
                .make_extras(&extras, &author(version), Utc::now())
                .await?;
            Ok(main)
        }
        Landing::Conflicts(_) => Err(FlowError::Refused("stale")),
        Landing::NotFound => Err(FlowError::Refused("not_found")),
    }
}

/// The sources a release's mappings read that are not saved yet.
pub(super) async fn missing_sources(
    store: &ReleaseStore,
    s: &Submission,
) -> Result<Vec<String>, FlowError> {
    let mut missing = Vec::new();
    for source in sources(s) {
        if !store.source_exists(&source).await? {
            missing.push(source);
        }
    }
    Ok(missing)
}

/// The first dataset of a release whose mapping would move its layers to
/// another bucket than the one they live in (decision 0114, layers per
/// bucket, ruling 3), as a refusal's reason. A bucket not marked for layers
/// yet is left to the prepare: a release may come before its bucket.
pub(super) async fn bucket_moved(
    store: &ReleaseStore,
    datasets: &[DatasetIn],
) -> Result<Option<String>, FlowError> {
    for d in datasets {
        let Ok(mapping) = crate::mapping::Mapping::parse(&d.mapping) else {
            continue;
        };
        if let Err(crate::layers_bucket::BucketRefused::Fixed) =
            crate::dataset_buckets::may_map(store.pool(), &mapping).await?
        {
            return Ok(Some(format!(
                "{}/mapping.yaml: bucket_fixed: its layers live in another bucket, which a mapping never changes",
                d.dataset
            )));
        }
    }
    Ok(None)
}

/// Discards a waiting draft.
pub async fn discard(
    catalog: &dyn ReleaseCatalog,
    store: &ReleaseStore,
    version: &str,
    account: &str,
) -> Result<(), FlowError> {
    pending(store, version).await?;
    catalog.discard(version).await?;
    store.decide(version, "discarded", None, account).await?;
    Ok(())
}

/// Restores every file an applied release changed to what `main` had
/// before it: one forward commit. `main`'s commit.
pub async fn restore(
    catalog: &dyn ReleaseCatalog,
    store: &ReleaseStore,
    version: &str,
    account: &str,
) -> Result<String, FlowError> {
    let r = store
        .get(version)
        .await?
        .ok_or(FlowError::Refused("not_found"))?;
    let landed = match (&r.state[..], &r.main_commit) {
        ("applied", Some(main)) => main.clone(),
        _ => return Err(FlowError::Refused("not_applied")),
    };
    let by = format!("{account} <{account}@accounts.invalid>");
    let main = catalog
        .restore(version, &landed, &by)
        .await?
        .ok_or(FlowError::Refused("not_found"))?;
    store
        .decide(version, "restored", Some(&main), account)
        .await?;
    Ok(main)
}

/// After a platform update (decision 0096): `main` compiled with this
/// version, once per version; what no longer compiles is recorded. `true`
/// when it ran.
pub async fn check_main(
    catalog: &dyn ReleaseCatalog,
    store: &ReleaseStore,
    platform_version: &str,
) -> Result<bool, FlowError> {
    if store.checked(platform_version).await? {
        return Ok(false);
    }
    let mappings = catalog.mappings().await?;
    let mut problems = Vec::new();
    for m in &mappings {
        let Some((mapping, rules)) = catalog.files_at("main", &m.dataset).await? else {
            continue;
        };
        let Ok(parsed) = crate::mapping::Mapping::parse(&mapping) else {
            problems
                .push(json!({ "dataset": m.dataset, "file": "mapping", "reason": "unreadable" }));
            continue;
        };
        let others: Vec<DatasetMapping> = mappings
            .iter()
            .filter(|o| o.dataset != m.dataset)
            .cloned()
            .collect();
        let files = rules.iter().map(|(f, y)| (f.as_str(), y.as_str()));
        if let Err(e) = compile_rules(&parsed.schema(), files, Some(&others)) {
            problems.push(
                json!({ "dataset": m.dataset, "file": e.file, "rule": e.rule,
                                  "reason": e.reason }),
            );
        }
    }
    store
        .record_check(platform_version, None, &json!(problems))
        .await?;
    Ok(true)
}

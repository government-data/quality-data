//! A staged release's items (core decision 0114): what a person may choose
//! to load, each with its change against the installation, the items it
//! needs, and the files `config/upstream` holds once a stage loads some.
//! Pure: the store and the catalog are read by [`super::stages`].
//!
//! | Item | Is |
//! | --- | --- |
//! | `source:<s>` | `catalog/sources/<s>.yaml` (declared server, its document) |
//! | `dataset:<d>` | `catalog/datasets/<d>.yaml`, the mapping |
//! | `rules:<d>/<file>` | a rules file, or its removal by the release |
//! | `layout:<s>/<series>` | a files source's layout |
//! | `document:<path>` | a map form document (`catalog/dimensions.yaml`, …) |
//! | `campaign:<name>` | a campaign, made once as a draft |
//! | `schedule:<name>` | a schedule, made once |
//! | `dashboards` | the release's dashboards, imported by the agent |

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use super::extras::{parsed_campaign, parsed_schedule};
use super::{declare, DatasetIn, RulesIn, Submission};
use crate::mapping::Mapping;

/// A dataset's files: its mapping and its rules files by name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Files {
    pub mapping: String,
    pub rules: BTreeMap<String, String>,
}

/// The catalog's datasets as a branch holds them, and the sources'
/// documents.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub datasets: BTreeMap<String, Files>,
    pub sources: BTreeMap<String, String>,
}

/// What the installation already has, besides the catalog.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Existing {
    /// Every dataset with a mapping on `main`.
    pub main_datasets: BTreeSet<String>,
    /// Sources saved or declared here.
    pub sources: BTreeSet<String>,
    pub campaigns: BTreeSet<String>,
    pub schedules: BTreeSet<String>,
}

/// One item of a release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Item {
    pub id: String,
    /// `sources`, `datasets`, `rules`, `layouts`, `documents`, `campaigns`,
    /// `schedules`, `dashboards`.
    pub group: &'static str,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dataset: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Against the installation: `new`, `changed`, `same`, `removes` (a
    /// rules file the release no longer has), `exists` (made once, left as
    /// it is).
    pub change: &'static str,
}

/// An item chosen whose needs are not met: what it needs, as item ids or
/// `source:<s>` for a source neither saved, declared nor in the release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Missing {
    pub item: String,
    pub needs: Vec<String>,
}

fn item(id: String, group: &'static str, name: &str, change: &'static str) -> Item {
    Item {
        id,
        group,
        name: name.to_string(),
        dataset: None,
        source: None,
        change,
    }
}

/// The source a mapping reads, if it reads one.
pub fn mapping_source(mapping: &str) -> Option<String> {
    Mapping::parse(mapping).ok()?.from.map(|f| f.value.source)
}

/// Every item of the release, grouped in its order, each compared with
/// `main` (for the catalog's) or with what exists.
pub fn items(s: &Submission, main: &Snapshot, upstream: &Snapshot, ex: &Existing) -> Vec<Item> {
    let mut out = Vec::new();
    for src in &s.sources {
        let change = if ex.sources.contains(&src.name) {
            if upstream.sources.contains_key(&src.name) {
                "same"
            } else {
                "exists"
            }
        } else {
            "new"
        };
        let mut i = item(format!("source:{}", src.name), "sources", &src.name, change);
        i.source = Some(src.name.clone());
        out.push(i);
    }
    for d in &s.datasets {
        let on_main = main.datasets.get(&d.dataset);
        let change = match on_main {
            None => "new",
            Some(f) if f.mapping == d.mapping => "same",
            Some(_) => "changed",
        };
        let mut i = item(
            format!("dataset:{}", d.dataset),
            "datasets",
            &d.dataset,
            change,
        );
        i.dataset = Some(d.dataset.clone());
        i.source = mapping_source(&d.mapping);
        out.push(i);
    }
    out.extend(rule_items(s, main, upstream));
    for l in &s.layouts {
        let mut i = item(
            format!("layout:{}/{}", l.source, l.series),
            "layouts",
            &l.series,
            "new",
        );
        i.source = Some(l.source.clone());
        out.push(i);
    }
    for d in &s.documents {
        out.push(item(
            format!("document:{}", d.path),
            "documents",
            &d.path,
            "new",
        ));
    }
    out.extend(extra_items(s, ex));
    if s.dashboards > 0 {
        out.push(item("dashboards".into(), "dashboards", "dashboards", "new"));
    }
    out
}

/// The rules files of every dataset, and those the last release loaded
/// that this one no longer has.
fn rule_items(s: &Submission, main: &Snapshot, upstream: &Snapshot) -> Vec<Item> {
    let mut out = Vec::new();
    for d in &s.datasets {
        let on_main = main.datasets.get(&d.dataset);
        for r in &d.rules {
            let change = match on_main.and_then(|f| f.rules.get(&r.file)) {
                None => "new",
                Some(y) if *y == r.yaml => "same",
                Some(_) => "changed",
            };
            let mut i = item(rules_id(&d.dataset, &r.file), "rules", &r.file, change);
            i.dataset = Some(d.dataset.clone());
            out.push(i);
        }
        // A file the last release loaded and this one no longer has.
        for file in upstream
            .datasets
            .get(&d.dataset)
            .into_iter()
            .flat_map(|f| f.rules.keys())
            .filter(|f| !d.rules.iter().any(|r| r.file == **f))
        {
            let mut i = item(rules_id(&d.dataset, file), "rules", file, "removes");
            i.dataset = Some(d.dataset.clone());
            out.push(i);
        }
    }
    out
}

/// The campaigns and schedules the release makes once.
fn extra_items(s: &Submission, ex: &Existing) -> Vec<Item> {
    let mut out = Vec::new();
    for c in &s.extras.campaigns {
        let name = parsed_campaign(c).map(|p| p.name).unwrap_or(c.name.clone());
        let change = if ex.campaigns.iter().any(|n| n.eq_ignore_ascii_case(&name)) {
            "exists"
        } else {
            "new"
        };
        out.push(item(
            format!("campaign:{}", c.name),
            "campaigns",
            &name,
            change,
        ));
    }
    for sc in &s.extras.schedules {
        let change = if ex.schedules.contains(&sc.name) {
            "exists"
        } else {
            "new"
        };
        let mut i = item(
            format!("schedule:{}", sc.name),
            "schedules",
            &sc.name,
            change,
        );
        i.dataset = schedule_dataset(sc);
        out.push(i);
    }
    out
}

/// The sources the release's mappings read, and those it declares.
pub fn source_names(s: &Submission) -> Vec<String> {
    let mut out = super::sources(s);
    out.extend(s.sources.iter().map(|x| x.name.clone()));
    out.sort();
    out.dedup();
    out
}

pub fn rules_id(dataset: &str, file: &str) -> String {
    format!("rules:{dataset}/{file}")
}

fn schedule_dataset(sc: &super::ScheduleIn) -> Option<String> {
    let (spec, _) = parsed_schedule(sc, chrono::Utc::now()).ok()?;
    match spec.target {
        crate::schedule::Target::Cut { dataset, .. } => Some(dataset),
        crate::schedule::Target::Job { dataset, .. } => dataset,
    }
}

/// Each chosen item whose needs are neither met here, nor loaded by an
/// earlier stage (`loaded`), nor chosen with it. Empty: the stage may load.
pub fn missing(
    s: &Submission,
    chosen: &BTreeSet<String>,
    loaded: &BTreeSet<String>,
    upstream: &Snapshot,
    ex: &Existing,
) -> Vec<Missing> {
    let with = |id: &str| chosen.contains(id) || loaded.contains(id);
    let source_ready = |name: &str| ex.sources.contains(name) || with(&format!("source:{name}"));
    let dataset_ready =
        |name: &str| ex.main_datasets.contains(name) || with(&format!("dataset:{name}"));
    let mut out = Vec::new();
    for id in chosen {
        let mut needs = Vec::new();
        if let Some(d) = id.strip_prefix("dataset:") {
            let src = s
                .datasets
                .iter()
                .find(|x| x.dataset == d)
                .and_then(|x| mapping_source(&x.mapping));
            if let Some(src) = src.filter(|x| !source_ready(x)) {
                needs.push(format!("source:{src}"));
            }
        } else if let Some(rest) = id.strip_prefix("rules:") {
            let d = rest.split_once('/').map_or(rest, |(d, _)| d);
            if !upstream.datasets.contains_key(d) && !with(&format!("dataset:{d}")) {
                needs.push(format!("dataset:{d}"));
            }
        } else if let Some(rest) = id.strip_prefix("layout:") {
            let src = rest.split_once('/').map_or(rest, |(x, _)| x);
            if !source_ready(src) {
                needs.push(format!("source:{src}"));
            }
        } else if let Some(name) = id.strip_prefix("campaign:") {
            let datasets = s
                .extras
                .campaigns
                .iter()
                .find(|c| c.name == name)
                .and_then(|c| parsed_campaign(c).ok())
                .map(|c| c.datasets)
                .unwrap_or_default();
            needs.extend(
                datasets
                    .into_iter()
                    .filter(|d| !dataset_ready(d))
                    .map(|d| format!("dataset:{d}")),
            );
        } else if let Some(name) = id.strip_prefix("schedule:") {
            let dataset = s
                .extras
                .schedules
                .iter()
                .find(|x| x.name == name)
                .and_then(schedule_dataset);
            if let Some(d) = dataset.filter(|d| !dataset_ready(d)) {
                needs.push(format!("dataset:{d}"));
            }
        }
        if !needs.is_empty() {
            out.push(Missing {
                item: id.clone(),
                needs,
            });
        }
    }
    out
}

/// `config/upstream` after the stage: what it held, with the chosen
/// catalog items of the release over it (a mapping, a rules file put or
/// removed) and the chosen sources' documents.
pub fn upstream_after(upstream: &Snapshot, s: &Submission, chosen: &BTreeSet<String>) -> Snapshot {
    let mut out = upstream.clone();
    for d in &s.datasets {
        if chosen.contains(&format!("dataset:{}", d.dataset)) {
            out.datasets.entry(d.dataset.clone()).or_default().mapping = d.mapping.clone();
        }
        let Some(files) = out.datasets.get_mut(&d.dataset) else {
            continue;
        };
        for r in &d.rules {
            if chosen.contains(&rules_id(&d.dataset, &r.file)) {
                files.rules.insert(r.file.clone(), r.yaml.clone());
            }
        }
        files.rules.retain(|f, _| {
            d.rules.iter().any(|r| r.file == *f) || !chosen.contains(&rules_id(&d.dataset, f))
        });
    }
    for src in &s.sources {
        if !chosen.contains(&format!("source:{}", src.name)) {
            continue;
        }
        if let Some(doc) = declare(src).ok().and_then(|d| d.document()) {
            out.sources.insert(src.name.clone(), doc);
        }
    }
    out
}

/// The datasets the stage changes, as `main` will hold them after it (its
/// files with the chosen ones over them), for the one compile check.
pub fn touched_after(main: &Snapshot, s: &Submission, chosen: &BTreeSet<String>) -> Vec<DatasetIn> {
    let mut out = Vec::new();
    for d in &s.datasets {
        let mapping_chosen = chosen.contains(&format!("dataset:{}", d.dataset));
        let rules_chosen: Vec<&RulesIn> = d
            .rules
            .iter()
            .filter(|r| chosen.contains(&rules_id(&d.dataset, &r.file)))
            .collect();
        let removed: Vec<&String> = chosen
            .iter()
            .filter_map(|id| id.strip_prefix(&format!("rules:{}/", d.dataset)))
            .filter(|f| !d.rules.iter().any(|r| r.file == *f))
            .map(|_| &d.dataset)
            .collect();
        if !mapping_chosen && rules_chosen.is_empty() && removed.is_empty() {
            continue;
        }
        let base = main.datasets.get(&d.dataset).cloned().unwrap_or_default();
        let mapping = if mapping_chosen || base.mapping.is_empty() {
            d.mapping.clone()
        } else {
            base.mapping.clone()
        };
        let mut rules = base.rules.clone();
        for r in rules_chosen {
            rules.insert(r.file.clone(), r.yaml.clone());
        }
        rules.retain(|f, _| {
            d.rules.iter().any(|r| r.file == *f) || !chosen.contains(&rules_id(&d.dataset, f))
        });
        out.push(DatasetIn {
            dataset: d.dataset.clone(),
            mapping,
            rules: rules
                .into_iter()
                .map(|(file, yaml)| RulesIn { file, yaml })
                .collect(),
        });
    }
    out
}

/// Whether the stage changes the catalog (a branch merge is needed).
pub fn touches_catalog(chosen: &BTreeSet<String>) -> bool {
    chosen
        .iter()
        .any(|i| i.starts_with("dataset:") || i.starts_with("rules:") || i.starts_with("source:"))
}

#[cfg(test)]
#[path = "stage_items_tests.rs"]
mod tests;

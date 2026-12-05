//! An entity's configuration release taken from the update agent (core
//! decision 0096, quality-sdk decision 0024): checked whole (each mapping
//! read, each rules file linted and compiled as an evaluate compiles it,
//! with the release's and `main`'s other mappings for its references),
//! then written on `config/upstream` and landed: straight on `main` when
//! the catalog has no dataset, otherwise as one draft of the whole release
//! that a steward approves. A newer release supersedes a draft that waits.
//! Names, versions and reason classes only reach the store and the audit.

use serde::{Deserialize, Serialize};

use crate::catalog::DatasetMapping;
use crate::mapping::Mapping;
use crate::rules_compile::compile_rules;
use crate::source::valid_name;

/// A rules file of the release.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct RulesIn {
    pub file: String,
    pub yaml: String,
}

/// A dataset of the release.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DatasetIn {
    pub dataset: String,
    pub mapping: String,
    #[serde(default)]
    pub rules: Vec<RulesIn>,
}

/// `PUT /updater/v1/configuration/{version}`'s body.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Submission {
    pub version: String,
    pub source_tag: String,
    pub source_commit: String,
    pub repository: String,
    pub sha256: String,
    pub operator: String,
    #[serde(default)]
    pub dry_run: bool,
    pub datasets: Vec<DatasetIn>,
    /// The sources it declares, without secrets (quality-sdk decision 0025).
    #[serde(default)]
    pub sources: Vec<SourceIn>,
    /// The campaigns and schedules it carries (quality-sdk decision 0025).
    #[serde(flatten)]
    pub extras: Extras,
}

/// A file changed both here and by the release since the last one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conflict {
    pub dataset: String,
    /// `mapping`, or the rules file's name.
    pub file: String,
}

/// A release as the store keeps it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Record {
    pub version: String,
    pub sha256: String,
    pub repository: String,
    pub source_tag: String,
    pub source_commit: String,
    pub operator: String,
    /// `pending_approval`, `applied`, `refused`, `superseded`,
    /// `discarded`, `restored`.
    pub state: String,
    pub datasets: Vec<String>,
    pub conflicts: Vec<Conflict>,
    pub reason: Option<String>,
    pub upstream_commit: Option<String>,
    pub main_commit: Option<String>,
    pub dashboards: Option<serde_json::Value>,
    pub received_at: String,
    pub decided_by: Option<String>,
}

/// Why a release is refused before it reaches any branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// `dataset/file[: rule]: reason`, names and classes only.
    pub reason: String,
}

/// A semantic version, as a name part: digits, letters, `.`, `-`, `+`.
pub fn valid_version(version: &str) -> bool {
    let mut parts = version.splitn(3, '.');
    let numeric =
        |p: Option<&str>| p.is_some_and(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()));
    let patch = |p: Option<&str>| p.is_some_and(|p| p.starts_with(|c: char| c.is_ascii_digit()));
    let core_ok = numeric(parts.next()) && numeric(parts.next()) && patch(parts.next());
    core_ok
        && version.len() <= 64
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
}

/// A rules file's name: `<name>.yaml`, a plain name.
fn valid_file(file: &str) -> bool {
    file.strip_suffix(".yaml").is_some_and(|stem| {
        !stem.is_empty()
            && !stem.starts_with('.')
            && stem.len() <= 120
            && stem
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
    })
}

/// The release's shape: its version, its names, each dataset once, the
/// recorded tag `v<version>`, a SHA-256.
pub fn check_shape(s: &Submission, version: &str) -> Result<(), Refusal> {
    let refuse = |why: String| Err(Refusal { reason: why });
    if s.version != version || !valid_version(version) {
        return refuse(format!(
            "version {version:?}: not the body's, or not a version"
        ));
    }
    if s.source_tag != format!("v{version}") {
        return refuse(format!("source_tag {:?}: not v{version}", s.source_tag));
    }
    if s.sha256.len() != 64 || !s.sha256.chars().all(|c| c.is_ascii_hexdigit()) {
        return refuse("sha256: not a SHA-256".into());
    }
    if s.datasets.is_empty() {
        return refuse("no dataset: nothing to apply".into());
    }
    let mut seen = std::collections::BTreeSet::new();
    for d in &s.datasets {
        if !valid_name(&d.dataset) || !seen.insert(d.dataset.as_str()) {
            return refuse(format!("{}: not a dataset's name, or twice", d.dataset));
        }
        if let Some(r) = d.rules.iter().find(|r| !valid_file(&r.file)) {
            return refuse(format!("{}/{}: not a rules file's name", d.dataset, r.file));
        }
    }
    let mut declared = std::collections::BTreeSet::new();
    for src in &s.sources {
        if !declared.insert(src.name.as_str()) {
            return refuse(format!("catalog/sources/{}.yaml: twice", src.name));
        }
        declare(src).map_err(|why| Refusal { reason: why })?;
    }
    Ok(())
}

/// The one compile check over the whole release (decision 0090): each
/// mapping read and naming its dataset, each rules file of that dataset,
/// linted without errors, and compiled with the table's global rules and
/// every other mapping (the release's, then `main`'s) for its references.
pub fn check_compiles(s: &Submission, on_main: &[DatasetMapping]) -> Result<(), Refusal> {
    let refuse = |where_: String, reason: &str| Refusal {
        reason: format!("{where_}: {reason}"),
    };
    let mut all: Vec<DatasetMapping> = on_main
        .iter()
        .filter(|m| !s.datasets.iter().any(|d| d.dataset == m.dataset))
        .cloned()
        .collect();
    all.extend(s.datasets.iter().map(|d| DatasetMapping {
        dataset: d.dataset.clone(),
        yaml: d.mapping.clone(),
    }));
    for d in &s.datasets {
        let mapping = Mapping::parse(&d.mapping)
            .map_err(|_| refuse(format!("{}/mapping", d.dataset), "unreadable"))?;
        if mapping.dataset.value != d.dataset {
            return Err(refuse(format!("{}/mapping", d.dataset), "other_dataset"));
        }
        let schema = mapping.schema();
        let globals = d
            .rules
            .iter()
            .find(|r| r.file == quality_rules::model::GLOBAL_FILE)
            .map(|r| r.yaml.as_str());
        for r in &d.rules {
            let file = quality_rules::parse(&r.yaml)
                .map_err(|_| refuse(format!("{}/{}", d.dataset, r.file), "unreadable"))?;
            if file.dataset.value != d.dataset {
                return Err(refuse(format!("{}/{}", d.dataset, r.file), "other_dataset"));
            }
            let view = crate::rules_api::view(&r.yaml, &schema, Some(&r.file), globals);
            if view.findings.iter().any(|f| f.severity == "error") {
                return Err(refuse(format!("{}/{}", d.dataset, r.file), "lint"));
            }
        }
        let others: Vec<DatasetMapping> = all
            .iter()
            .filter(|m| m.dataset != d.dataset)
            .cloned()
            .collect();
        let files = d.rules.iter().map(|r| (r.file.as_str(), r.yaml.as_str()));
        compile_rules(&schema, files, Some(&others))
            .map_err(|e| refuse(d.dataset.clone(), &format!("uncompiled: {}", e.describe())))?;
    }
    Ok(())
}

/// Each mapping's full name (`database.schema.table`) names the database
/// its source reads (decision 0108): the saved source's, else the one the
/// release declares. `saved` holds each saved source's database by name.
pub fn check_databases(
    s: &Submission,
    saved: &std::collections::BTreeMap<String, Option<String>>,
) -> Result<(), Refusal> {
    let declared: std::collections::BTreeMap<String, Option<String>> = s
        .sources
        .iter()
        .filter_map(|d| declared::declare(d).ok())
        .map(|d| (d.name, d.fields.get("database").cloned()))
        .collect();
    for d in &s.datasets {
        let Some(from) = Mapping::parse(&d.mapping).ok().and_then(|m| m.from) else {
            continue;
        };
        let read = saved
            .get(&from.value.source)
            .or_else(|| declared.get(&from.value.source))
            .cloned()
            .flatten();
        if !from.value.reads_database(read.as_deref()) {
            return Err(Refusal {
                reason: format!(
                    "{}/mapping: source_database_differs: {} reads {}",
                    d.dataset,
                    from.value.source,
                    read.unwrap_or_default()
                ),
            });
        }
    }
    Ok(())
}

/// The sources the release's mappings read, by name, sorted, once each.
pub fn sources(s: &Submission) -> Vec<String> {
    let mut out: Vec<String> = s
        .datasets
        .iter()
        .filter_map(|d| {
            Mapping::parse(&d.mapping)
                .ok()?
                .from
                .map(|f| f.value.source)
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

mod declared;
pub mod extras;
pub mod flow;
mod store;

pub use declared::{declare, Declared, SourceIn};
pub use extras::{CampaignIn, Extras, ScheduleIn};
pub use store::ReleaseStore;

#[cfg(test)]
mod tests;

//! The campaigns and schedules a configuration release carries (quality-sdk
//! decision 0025, point 5): `catalog/campaigns/<name>.yaml` and
//! `catalog/schedules/<name>.yaml`. Checked with the release; created once
//! it reaches `main` (at once on an empty catalog, or when a steward
//! approves its draft): a campaign as a draft a steward approves, a
//! schedule as written. Each is created once: a campaign by its name, a
//! schedule by its file's name; one that exists is never changed.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::campaigns::Campaign;
use crate::schedule_store::{ScheduleSpec, SpecError};

/// A campaign's file of the release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CampaignIn {
    pub name: String,
    pub yaml: String,
}

/// A schedule's file of the release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduleIn {
    pub name: String,
    pub yaml: String,
}

/// What a release carries besides its datasets, kept with it until it
/// reaches `main`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Extras {
    #[serde(default)]
    pub campaigns: Vec<CampaignIn>,
    #[serde(default)]
    pub schedules: Vec<ScheduleIn>,
}

impl Extras {
    pub fn is_empty(&self) -> bool {
        self.campaigns.is_empty() && self.schedules.is_empty()
    }
}

/// A file's name, without its extension: `a-z`, `0-9`, `_`, `-`.
fn valid_stem(name: &str) -> bool {
    (1..=80).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-'))
}

/// A campaign file as decision 0112 names it: an `advisors:` key (the
/// files before it, read for one version: ruling 1) becomes `owners:`,
/// its `office` kind `group`, its list's `advisors` `codes`.
fn renamed_owners(mut raw: serde_json::Value) -> serde_json::Value {
    let Some(map) = raw.as_object_mut() else {
        return raw;
    };
    if map.contains_key("owners") {
        return raw;
    }
    let Some(mut scope) = map.remove("advisors") else {
        return raw;
    };
    tracing::warn!("a campaign says `advisors:`, renamed `owners:` (decision 0112)");
    if let Some(s) = scope.as_object_mut() {
        match s.get("kind").and_then(|k| k.as_str()) {
            Some("office") => {
                s.insert("kind".into(), "group".into());
                if let Some(o) = s.remove("office") {
                    s.insert("group".into(), o);
                }
            }
            Some("list") => {
                if let Some(l) = s.remove("advisors") {
                    s.insert("codes".into(), l);
                }
            }
            _ => {}
        }
    }
    map.insert("owners".into(), scope);
    raw
}

/// The campaign in `c`, checked.
pub fn parsed_campaign(c: &CampaignIn) -> Result<Campaign, String> {
    let at = |why: String| format!("catalog/campaigns/{}.yaml: {why}", c.name);
    if !valid_stem(&c.name) {
        return Err(at("not a file's name".into()));
    }
    let raw: serde_json::Value =
        serde_saphyr::from_str(&c.yaml).map_err(|_| at("not a campaign".into()))?;
    let parsed: Campaign =
        serde_json::from_value(renamed_owners(raw)).map_err(|_| at("not a campaign".into()))?;
    parsed
        .checked()
        .map_err(|i| at(format!("{}: not valid", i.0)))
}

/// The campaign in `c`, checked; its datasets among `datasets`.
pub fn campaign(c: &CampaignIn, datasets: &[&str]) -> Result<Campaign, String> {
    let at = |why: String| format!("catalog/campaigns/{}.yaml: {why}", c.name);
    let checked = parsed_campaign(c)?;
    if let Some(d) = checked
        .datasets
        .iter()
        .find(|d| !datasets.contains(&d.as_str()))
    {
        return Err(at(format!("dataset {d}: not in the catalog")));
    }
    Ok(checked)
}

/// The schedule in `s`, checked at `now`, with its first fire; its dataset
/// among `datasets`.
pub fn schedule(
    s: &ScheduleIn,
    datasets: &[&str],
    now: DateTime<Utc>,
) -> Result<(ScheduleSpec, DateTime<Utc>), String> {
    let at = |why: String| format!("catalog/schedules/{}.yaml: {why}", s.name);
    let (spec, first) = parsed_schedule(s, now)?;
    if let Some(d) = spec.dataset().filter(|d| !datasets.contains(d)) {
        return Err(at(format!("dataset {d}: not in the catalog")));
    }
    Ok((spec, first))
}

/// The schedule in `s`, checked at `now`, with its first fire.
pub fn parsed_schedule(
    s: &ScheduleIn,
    now: DateTime<Utc>,
) -> Result<(ScheduleSpec, DateTime<Utc>), String> {
    let at = |why: String| format!("catalog/schedules/{}.yaml: {why}", s.name);
    if !valid_stem(&s.name) {
        return Err(at("not a file's name".into()));
    }
    let spec: ScheduleSpec =
        serde_saphyr::from_str(&s.yaml).map_err(|_| at("not a schedule".into()))?;
    let first = spec.check(now).map_err(|e| {
        at(match e {
            SpecError::Schedule(_) => "when: it does not fire".into(),
            SpecError::Kind => "kind: not a job a schedule fires".into(),
            SpecError::Dataset => "dataset: missing".into(),
        })
    })?;
    Ok((spec, first))
}

/// Every campaign and schedule checked, each name once; the first reason
/// otherwise.
pub fn check(e: &Extras, datasets: &[&str], now: DateTime<Utc>) -> Result<(), String> {
    let mut seen = std::collections::BTreeSet::new();
    for c in &e.campaigns {
        if !seen.insert(("c", c.name.as_str())) {
            return Err(format!("catalog/campaigns/{}.yaml: twice", c.name));
        }
        campaign(c, datasets)?;
    }
    for s in &e.schedules {
        if !seen.insert(("s", s.name.as_str())) {
            return Err(format!("catalog/schedules/{}.yaml: twice", s.name));
        }
        schedule(s, datasets, now)?;
    }
    Ok(())
}

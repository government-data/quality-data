//! A source's quality dashboard (decision 0116): an opt-in check per
//! source, «Tablero de calidad de la fuente», kept as a top-level line of
//! the source's document in the catalog (`catalog/sources/<s>.yaml`, the
//! document decision 0115 keeps `monitoring:` in): `dashboard: true`;
//! absent or `false` is off. The analytics module asks which sources have
//! it on, with their mapped datasets
//! (`GET /internal/quality/v1/source-dashboards`, [`crate::results_callers`]),
//! and keeps one dashboard per such source.
//!
//! Pure: [`shown`], [`with_shown`], [`document`]; the routes are in
//! [`crate::source_dashboard_api`].

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

/// The document's top-level key.
pub const KEY: &str = "dashboard";

#[derive(Deserialize, Default)]
struct Line {
    #[serde(default)]
    dashboard: Option<bool>,
}

/// Whether the source's document `doc` has the check on (a document that
/// does not read, or none, is off).
pub fn shown(doc: Option<&str>) -> bool {
    let text = doc.unwrap_or_default();
    if text.trim().is_empty() {
        return false;
    }
    serde_saphyr::from_str::<Line>(text)
        .ok()
        .and_then(|l| l.dashboard)
        .unwrap_or(false)
}

/// Whether `line` is the document's top-level `dashboard:` line.
fn is_line(line: &str) -> bool {
    line.strip_prefix(KEY)
        .is_some_and(|rest| rest.trim_start().starts_with(':'))
}

/// `doc` with its top-level `dashboard:` line saying `on`: replaced where
/// it was, added at the end when there was none and `on`, taken out when
/// off (absent is off). Every other line is kept as it was.
pub fn with_shown(doc: &str, on: bool) -> String {
    let mut out = String::new();
    let mut put = false;
    for line in doc.split_inclusive('\n') {
        if is_line(line) {
            if on && !put {
                out.push_str("dashboard: true\n");
                put = true;
            }
            continue;
        }
        out.push_str(line);
    }
    if on && !put {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str("dashboard: true\n");
    }
    out
}

/// One source's dashboard, as the analytics module is told it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceDashboard {
    pub source: String,
    /// «Calidad · <fuente>».
    pub title: String,
    /// The datasets mapped from it, by name.
    pub datasets: Vec<String>,
}

/// What the internal route answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Document {
    pub sources: Vec<SourceDashboard>,
}

/// The dashboard's title for `source`.
pub fn title(source: &str) -> String {
    format!("Calidad · {source}")
}

/// The document of the sources with the check on (`on`) and the datasets
/// each maps (`mapped`, dataset → its source): each source once, by name,
/// its datasets sorted; a source no dataset reads from is left out (its
/// dashboard would draw nothing), as is a name that is no dataset's.
pub fn document(on: &BTreeSet<String>, mapped: &BTreeMap<String, String>) -> Document {
    let mut by: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for (dataset, source) in mapped {
        if on.contains(source) && crate::job_grants::is_name(dataset) {
            by.entry(source.as_str()).or_default().push(dataset.clone());
        }
    }
    Document {
        sources: by
            .into_iter()
            .map(|(s, datasets)| SourceDashboard {
                source: s.to_string(),
                title: title(s),
                datasets,
            })
            .collect(),
    }
}

/// What the analytics module last said it holds (`PUT
/// /internal/quality/v1/source-dashboards/state`, after each of its
/// passes): the sources whose dashboard it has now, and why its pass
/// failed, if it did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    /// The sources whose dashboard it holds.
    #[serde(default)]
    pub held: BTreeSet<String>,
    /// Why its last pass did not make the dashboards (a short cause, no data).
    #[serde(default)]
    pub error: Option<String>,
}

/// How long the analytics module may stay silent before a dashboard not
/// made yet is said to have failed: it reports every minute.
pub const SILENT_SECS: u64 = 300;

/// Where a source's dashboard stands, as its page shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// The check is off and BI holds none.
    Off,
    /// The check is on but no dataset is mapped from the source: BI makes none.
    NoDatasets,
    /// The check is on; BI has not made it yet.
    Creating,
    /// BI holds it: it opens.
    Ready,
    /// BI's last pass failed, or BI has said nothing for a while.
    Failed,
    /// The check is off; BI still holds it until its next pass.
    Removing,
}

/// The state of `source`'s dashboard: its check (`shown`), whether a
/// dataset is mapped from it, BI's last report and how old it is (in
/// seconds; none before the first one since quality started).
pub fn state(
    source: &str,
    shown: bool,
    has_datasets: bool,
    report: Option<(&Report, u64)>,
) -> State {
    let held = report.is_some_and(|(r, _)| r.held.contains(source));
    if !shown {
        return if held { State::Removing } else { State::Off };
    }
    if held {
        return State::Ready;
    }
    if !has_datasets {
        return State::NoDatasets;
    }
    match report {
        Some((r, _)) if r.error.is_some() => State::Failed,
        Some((_, age)) if age > SILENT_SECS => State::Failed,
        _ => State::Creating,
    }
}

/// The datasets mapped from each source, of the catalog's mappings
/// (dataset → its source).
pub fn by_source(mapped: &BTreeMap<String, String>) -> BTreeMap<String, Vec<String>> {
    let mut by: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (dataset, source) in mapped {
        if crate::job_grants::is_name(dataset) {
            by.entry(source.clone()).or_default().push(dataset.clone());
        }
    }
    by
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn the_line_is_read_and_written_keeping_the_rest() {
        let doc = "monitoring:\n  enabled: true\n  notify:\n    mail: true\n";
        assert!(!shown(Some(doc)));
        assert!(!shown(None));
        assert!(!shown(Some("not: [yaml")));
        let on = with_shown(doc, true);
        assert_eq!(on, format!("{doc}dashboard: true\n"));
        assert!(shown(Some(&on)));
        assert_eq!(
            lw_settings(&on),
            lw_settings(doc),
            "the loads' watch reads the same"
        );
        assert_eq!(with_shown(&on, false), doc);
        assert_eq!(with_shown(&on, true), on, "idempotent");
        assert_eq!(with_shown("", true), "dashboard: true\n");
        assert_eq!(
            with_shown("dashboard: false\nx: 1", true),
            "dashboard: true\nx: 1"
        );
        assert!(!shown(Some("dashboard: false\n")));
        assert_eq!(
            with_shown("driver: files\ndashboards: 1\n", true),
            "driver: files\ndashboards: 1\ndashboard: true\n",
            "another key that starts the same is no line of ours"
        );
    }

    fn lw_settings(doc: &str) -> String {
        quality_load_watch::write(&quality_load_watch::parse(Some(doc)).unwrap())
    }

    #[test]
    fn only_checked_sources_with_a_mapped_dataset() {
        let on: BTreeSet<String> = ["sqlserver".to_string(), "vacia".to_string()].into();
        let mapped: BTreeMap<String, String> = [
            ("clientes".to_string(), "sqlserver".to_string()),
            ("asesores".to_string(), "sqlserver".to_string()),
            ("ventas".to_string(), "pw_flujo".to_string()),
            ("Mal-Nombre".to_string(), "sqlserver".to_string()),
        ]
        .into();
        let d = document(&on, &mapped);
        assert_eq!(d.sources.len(), 1);
        assert_eq!(d.sources[0].source, "sqlserver");
        assert_eq!(d.sources[0].title, "Calidad · sqlserver");
        assert_eq!(d.sources[0].datasets, ["asesores", "clientes"]);
    }

    #[test]
    fn a_dashboard_s_state_follows_the_check_and_bi_s_report() {
        let held = Report {
            held: ["a".to_string()].into(),
            error: None,
        };
        let failed = Report {
            held: BTreeSet::new(),
            error: Some("no_generic".into()),
        };
        let empty = Report::default();
        assert_eq!(state("a", false, true, None), State::Off);
        assert_eq!(state("a", false, true, Some((&held, 5))), State::Removing);
        assert_eq!(state("a", true, true, None), State::Creating);
        assert_eq!(state("a", true, true, Some((&empty, 5))), State::Creating);
        assert_eq!(state("a", true, true, Some((&held, 5))), State::Ready);
        assert_eq!(
            state("a", true, true, Some((&held, 9999))),
            State::Ready,
            "held is held, however old the word"
        );
        assert_eq!(state("a", true, true, Some((&failed, 5))), State::Failed);
        assert_eq!(state("a", true, true, Some((&empty, 301))), State::Failed);
        assert_eq!(
            state("a", true, false, Some((&empty, 5))),
            State::NoDatasets
        );
        assert_eq!(state("b", true, true, Some((&held, 5))), State::Creating);
    }

    proptest! {
        #[test]
        fn writing_then_reading_says_what_was_written(
            body in proptest::collection::btree_map("[a-z]{1,8}", "[a-z0-9]{1,5}", 0..5),
            first in any::<bool>(),
            then in any::<bool>(),
        ) {
            let doc: String = body.iter().map(|(k, v)| format!("{k}: {v}\n")).collect();
            let once = with_shown(&doc, first);
            prop_assert_eq!(shown(Some(&once)), first);
            let twice = with_shown(&once, then);
            prop_assert_eq!(shown(Some(&twice)), then);
            prop_assert_eq!(with_shown(&twice, false), with_shown(&doc, false));
        }
    }
}

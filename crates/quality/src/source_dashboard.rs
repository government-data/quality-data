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

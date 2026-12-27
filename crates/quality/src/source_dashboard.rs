//! A source's quality dashboard (decision 0116, per-table check of
//! 2026-12-27): an opt-in check per table, «Tablero de calidad», kept as a
//! top-level line of its source's document in the catalog
//! (`catalog/sources/<s>.yaml`, the document decision 0115 keeps
//! `monitoring:` in): `dashboard: ["asesores", "clientes"]`, the datasets
//! mapped from the source that its dashboard shows. Absent, `false`, an
//! empty list, or the first form's `true` (no table named) is none: a
//! source's dashboard exists only once a table is checked, and a table
//! mapped later starts unchecked. The analytics module asks which sources
//! have tables checked, with those datasets
//! (`GET /internal/quality/v1/source-dashboards`, [`crate::results_callers`]),
//! and keeps one dashboard per such source, showing only them.
//!
//! Pure: [`chosen`], [`with_chosen`], [`document`], [`state`],
//! [`table_state`]; the routes are in [`crate::source_dashboard_api`].

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

/// The document's top-level key.
pub const KEY: &str = "dashboard";

/// What the line may hold: the tables' list, or a bare `true`/`false`
/// (the first form's, read as none).
#[derive(Deserialize)]
#[serde(untagged)]
enum Value {
    Tables(Vec<String>),
    #[allow(dead_code)]
    Flag(bool),
}

#[derive(Deserialize, Default)]
struct Line {
    #[serde(default)]
    dashboard: Option<Value>,
}

/// The datasets checked in the source's document `doc` (plain names only;
/// a document that does not read, or none, or a bare flag, checks none).
pub fn chosen(doc: Option<&str>) -> BTreeSet<String> {
    let text = own_lines(doc.unwrap_or_default());
    if text.trim().is_empty() {
        return BTreeSet::new();
    }
    match serde_saphyr::from_str::<Line>(&text)
        .ok()
        .and_then(|l| l.dashboard)
    {
        Some(Value::Tables(names)) => names
            .into_iter()
            .filter(|n| crate::job_grants::is_name(n))
            .collect(),
        _ => BTreeSet::new(),
    }
}

/// The document's top-level `dashboard:` line and the lines continuing
/// it, alone: the other keys' values are not this line's to read (a
/// number YAML cannot hold, `1e310`, made the whole document unread).
fn own_lines(doc: &str) -> String {
    let mut out = String::new();
    let mut taking = false;
    for l in doc.split_inclusive('\n') {
        if taking && continues(l) {
            out.push_str(l);
            continue;
        }
        taking = is_line(l);
        if taking {
            out.push_str(l);
            if !l.ends_with('\n') {
                out.push('\n');
            }
        }
    }
    out
}

/// Whether the document checks any table.
pub fn shown(doc: Option<&str>) -> bool {
    !chosen(doc).is_empty()
}

/// Whether `line` is the document's top-level `dashboard:` line.
fn is_line(line: &str) -> bool {
    line.strip_prefix(KEY)
        .is_some_and(|rest| rest.trim_start().starts_with(':'))
}

/// Whether `line` continues the top-level key above it (an indented line,
/// or a block list's `- item` at the start).
fn continues(line: &str) -> bool {
    line.starts_with(' ') || line.starts_with('\t') || line.starts_with('-')
}

/// The line written for `tables` (none when empty).
fn line_for(tables: &BTreeSet<String>) -> Option<String> {
    let names: Vec<&str> = tables
        .iter()
        .filter(|n| crate::job_grants::is_name(n))
        .map(String::as_str)
        .collect();
    // Quoted: a bare `y` or `null` would read as no name.
    let quoted: Vec<String> = names.iter().map(|n| format!("\"{n}\"")).collect();
    (!names.is_empty()).then(|| format!("{KEY}: [{}]\n", quoted.join(", ")))
}

/// `doc` with its top-level `dashboard:` line naming `tables`: replaced
/// where it was (a block list under it too), added at the end when there
/// was none, taken out when `tables` is empty (absent is none). Every other
/// line is kept as it was.
pub fn with_chosen(doc: &str, tables: &BTreeSet<String>) -> String {
    let line = line_for(tables);
    let mut out = String::new();
    let mut put = false;
    let mut skipping = false;
    for l in doc.split_inclusive('\n') {
        if skipping && continues(l) {
            continue;
        }
        skipping = false;
        if is_line(l) {
            skipping = true;
            if let (Some(text), false) = (&line, put) {
                out.push_str(text);
                put = true;
            }
            continue;
        }
        out.push_str(l);
    }
    if let (Some(text), false) = (&line, put) {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(text);
    }
    out
}

/// The datasets of `chosen` still mapped from the source (`mapped`, its
/// datasets): a name no longer mapped is dropped.
pub fn kept(chosen: &BTreeSet<String>, mapped: &[String]) -> BTreeSet<String> {
    mapped
        .iter()
        .filter(|d| chosen.contains(*d))
        .cloned()
        .collect()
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

/// The document of the tables checked per source (`on`, source → its
/// checked datasets) and the datasets each maps (`mapped`, dataset → its
/// source): each source once, by name, with the datasets both checked and
/// mapped from it, sorted; a source with none is left out (BI makes no
/// dashboard for it, and removes the one it had), as is a name that is no
/// dataset's.
pub fn document(
    on: &BTreeMap<String, BTreeSet<String>>,
    mapped: &BTreeMap<String, String>,
) -> Document {
    let mut by: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for (dataset, source) in mapped {
        if on.get(source).is_some_and(|c| c.contains(dataset))
            && crate::job_grants::is_name(dataset)
        {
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
/// passes): the sources whose dashboard it has now, the datasets each
/// shows, and why its pass failed, if it did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    /// The sources whose dashboard it holds.
    #[serde(default)]
    pub held: BTreeSet<String>,
    /// The datasets each held dashboard shows (source → datasets); an
    /// analytics module that does not say (before the per-table check)
    /// leaves it empty, and a held source then stands for all its tables.
    #[serde(default)]
    pub datasets: BTreeMap<String, BTreeSet<String>>,
    /// Why its last pass did not make the dashboards (a short cause, no data).
    #[serde(default)]
    pub error: Option<String>,
}

impl Report {
    /// Whether BI's dashboard of `source` shows `dataset` now.
    pub fn shows(&self, source: &str, dataset: &str) -> bool {
        self.held.contains(source)
            && self
                .datasets
                .get(source)
                .is_none_or(|ds| ds.contains(dataset))
    }
}

/// How long the analytics module may stay silent before a dashboard not
/// made yet is said to have failed: it reports every minute.
pub const SILENT_SECS: u64 = 300;

/// Where a source's dashboard (or one table's place in it) stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// No table checked (this one unchecked) and BI holds none (does not show it).
    Off,
    /// Tables are checked but none is mapped from the source any more: BI makes none.
    NoDatasets,
    /// Checked; BI has not made it (put the table in) yet.
    Creating,
    /// BI holds it (shows the table): it opens.
    Ready,
    /// BI's last pass failed, or BI has said nothing for a while.
    Failed,
    /// Unchecked; BI still holds it (shows the table) until its next pass.
    Removing,
}

/// A checked item that BI does not hold yet: being made, or failed.
fn waiting(report: Option<(&Report, u64)>) -> State {
    match report {
        Some((r, _)) if r.error.is_some() => State::Failed,
        Some((_, age)) if age > SILENT_SECS => State::Failed,
        _ => State::Creating,
    }
}

/// The state of `source`'s dashboard: whether a table is checked
/// (`shown`), whether a checked one is mapped from it (`has_datasets`),
/// BI's last report and how old it is (in seconds; none before the first
/// one since quality started).
pub fn state(
    source: &str,
    shown: bool,
    has_datasets: bool,
    report: Option<(&Report, u64)>,
) -> State {
    let held = report.is_some_and(|(r, _)| r.held.contains(source));
    if !shown || !has_datasets {
        return if held {
            State::Removing
        } else if shown {
            State::NoDatasets
        } else {
            State::Off
        };
    }
    if held {
        return State::Ready;
    }
    waiting(report)
}

/// The state of `dataset`'s place in `source`'s dashboard: whether it is
/// checked (`checked`) and whether BI's dashboard shows it now.
pub fn table_state(
    source: &str,
    dataset: &str,
    checked: bool,
    report: Option<(&Report, u64)>,
) -> State {
    let shows = report.is_some_and(|(r, _)| r.shows(source, dataset));
    match (checked, shows) {
        (false, false) => State::Off,
        (false, true) => State::Removing,
        (true, true) => State::Ready,
        (true, false) => waiting(report),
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

    fn set(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    #[test]
    fn the_line_is_read_and_written_keeping_the_rest() {
        let doc = "monitoring:\n  enabled: true\n  notify:\n    mail: true\n";
        assert!(chosen(Some(doc)).is_empty());
        assert!(chosen(None).is_empty());
        assert!(chosen(Some("not: [yaml")).is_empty());
        let on = with_chosen(doc, &set(&["clientes", "asesores"]));
        assert_eq!(
            on,
            format!("{doc}dashboard: [\"asesores\", \"clientes\"]\n")
        );
        assert_eq!(chosen(Some(&on)), set(&["asesores", "clientes"]));
        assert_eq!(
            lw_settings(&on),
            lw_settings(doc),
            "the loads' watch reads the same"
        );
        assert_eq!(with_chosen(&on, &BTreeSet::new()), doc);
        assert_eq!(
            with_chosen(&on, &set(&["asesores", "clientes"])),
            on,
            "idempotent"
        );
        assert_eq!(with_chosen("", &set(&["a"])), "dashboard: [\"a\"]\n");
        assert_eq!(
            with_chosen("dashboard: false\nx: 1", &set(&["a"])),
            "dashboard: [\"a\"]\nx: 1"
        );
        assert_eq!(
            with_chosen("driver: files\ndashboards: 1\n", &set(&["a"])),
            "driver: files\ndashboards: 1\ndashboard: [\"a\"]\n",
            "another key that starts the same is no line of ours"
        );
    }

    #[test]
    fn the_first_form_s_flag_checks_no_table() {
        assert!(chosen(Some("dashboard: true\n")).is_empty());
        assert!(!shown(Some("dashboard: true\n")));
        assert!(chosen(Some("dashboard: false\n")).is_empty());
        assert_eq!(
            with_chosen("dashboard: true\n", &set(&["a"])),
            "dashboard: [\"a\"]\n"
        );
        assert_eq!(
            with_chosen("dashboard: true\nx: 1\n", &BTreeSet::new()),
            "x: 1\n"
        );
    }

    #[test]
    fn a_block_list_written_by_hand_is_read_and_replaced_whole() {
        let doc = "dashboard:\n  - clientes\n  - Mal-Nombre\nmonitoring:\n  enabled: true\n";
        assert_eq!(chosen(Some(doc)), set(&["clientes"]), "plain names only");
        assert_eq!(
            with_chosen(doc, &set(&["asesores"])),
            "dashboard: [\"asesores\"]\nmonitoring:\n  enabled: true\n"
        );
        assert_eq!(
            with_chosen("dashboard:\n- a\n- b\nx: 1\n", &BTreeSet::new()),
            "x: 1\n"
        );
    }

    #[test]
    fn only_names_still_mapped_are_kept() {
        let mapped = vec!["asesores".to_string(), "clientes".to_string()];
        assert_eq!(
            kept(&set(&["clientes", "borrado"]), &mapped),
            set(&["clientes"])
        );
    }

    fn lw_settings(doc: &str) -> String {
        quality_load_watch::write(&quality_load_watch::parse(Some(doc)).unwrap())
    }

    #[test]
    fn only_checked_tables_still_mapped() {
        let on: BTreeMap<String, BTreeSet<String>> = [
            (
                "sqlserver".to_string(),
                set(&["clientes", "asesores", "borrado"]),
            ),
            ("vacia".to_string(), set(&["nada"])),
            ("pw_flujo".to_string(), BTreeSet::new()),
        ]
        .into();
        let mapped: BTreeMap<String, String> = [
            ("clientes".to_string(), "sqlserver".to_string()),
            ("asesores".to_string(), "sqlserver".to_string()),
            ("transacciones".to_string(), "sqlserver".to_string()),
            ("ventas".to_string(), "pw_flujo".to_string()),
            ("Mal-Nombre".to_string(), "sqlserver".to_string()),
        ]
        .into();
        let d = document(&on, &mapped);
        assert_eq!(d.sources.len(), 1);
        assert_eq!(d.sources[0].source, "sqlserver");
        assert_eq!(d.sources[0].title, "Calidad · sqlserver");
        assert_eq!(
            d.sources[0].datasets,
            ["asesores", "clientes"],
            "an unchecked table is not shown"
        );
    }

    #[test]
    fn a_dashboard_s_state_follows_the_checks_and_bi_s_report() {
        let held = Report {
            held: set(&["a"]),
            ..Report::default()
        };
        let failed = Report {
            error: Some("no_generic".into()),
            ..Report::default()
        };
        let empty = Report::default();
        assert_eq!(state("a", false, false, None), State::Off);
        assert_eq!(state("a", false, false, Some((&held, 5))), State::Removing);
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
        assert_eq!(
            state("a", true, false, Some((&held, 5))),
            State::Removing,
            "checked tables no longer mapped: BI removes it"
        );
        assert_eq!(state("b", true, true, Some((&held, 5))), State::Creating);
    }

    #[test]
    fn a_table_s_state_follows_its_check_and_what_bi_shows() {
        let shows = Report {
            held: set(&["s"]),
            datasets: [("s".to_string(), set(&["a"]))].into(),
            error: None,
        };
        let older = Report {
            held: set(&["s"]),
            ..Report::default()
        };
        assert_eq!(table_state("s", "a", true, Some((&shows, 5))), State::Ready);
        assert_eq!(
            table_state("s", "b", true, Some((&shows, 5))),
            State::Creating,
            "checked, not in BI's dashboard yet"
        );
        assert_eq!(
            table_state("s", "a", false, Some((&shows, 5))),
            State::Removing
        );
        assert_eq!(table_state("s", "b", false, Some((&shows, 5))), State::Off);
        assert_eq!(table_state("s", "b", true, None), State::Creating);
        assert_eq!(
            table_state("s", "b", true, Some((&older, 5))),
            State::Ready,
            "a BI that does not name its datasets: held stands for all"
        );
        assert_eq!(
            table_state("s", "b", true, Some((&shows, 400))),
            State::Failed
        );
    }

    proptest! {
        #[test]
        fn writing_then_reading_says_what_was_written(
            body in proptest::collection::btree_map("[a-z]{1,8}", "[a-z0-9]{1,5}", 0..5),
            first in proptest::collection::btree_set("[a-z][a-z0-9_]{0,8}", 0..4),
            then in proptest::collection::btree_set("[a-z][a-z0-9_]{0,8}", 0..4),
        ) {
            let doc: String = body
                .iter()
                .filter(|(k, _)| k.as_str() != KEY)
                .map(|(k, v)| format!("{k}: {v}\n"))
                .collect();
            let once = with_chosen(&doc, &first);
            prop_assert_eq!(chosen(Some(&once)), first);
            let twice = with_chosen(&once, &then);
            prop_assert_eq!(chosen(Some(&twice)), then);
            prop_assert_eq!(with_chosen(&twice, &BTreeSet::new()), doc);
        }
    }
}

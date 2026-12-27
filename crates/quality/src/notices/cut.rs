//! A cut's notification (`quality:cut:<dataset>:<cut>`): `running` from
//! the moment it is opened (or its schedule's fire waits), with its chain's
//! stage as `step n of m` (prepare, convert for a files source, extract,
//! derive when it has silver, evaluate) or what it waits for; `done` with
//! the records evaluated and the rules with findings; `failed` with the
//! step, the reason and the engine's message. For whoever may view the
//! dataset's pipeline, linked to its cuts.

use chrono::{DateTime, NaiveDate, Utc};
use serde_json::{json, Value};
use texts::Language;

use super::{audience, body, both, both_with, fact, key, reason, text, Notice, State};

/// The pipelines' view (`quality:ViewPipelines` on `pipeline/<dataset>`),
/// as the cuts' list asks.
pub const VIEW: &str = crate::dataset_api::VIEW;

/// The stages a person reads, in a chain's order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Prepare,
    Convert,
    Extract,
    Derive,
    Evaluate,
}

impl Stage {
    /// The stage a chain step's kind belongs to: the catalog's setup with
    /// prepare, the source's fingerprint with extract, domains and the
    /// owners' directory with evaluate.
    pub fn of(kind: &str) -> Option<Self> {
        Some(match kind {
            "catalog" | "prepare" => Self::Prepare,
            "convert" => Self::Convert,
            "fingerprint" | "extract" => Self::Extract,
            "derive" => Self::Derive,
            "domains" | "directory" | "evaluate" => Self::Evaluate,
            _ => return None,
        })
    }

    fn word(self) -> &'static str {
        match self {
            Self::Prepare => "prepare",
            Self::Convert => "convert",
            Self::Extract => "extract",
            Self::Derive => "derive",
            Self::Evaluate => "evaluate",
        }
    }
}

/// A chain's stages in order, once each; a chain not known (started
/// before its steps were kept) as most are.
pub fn stages(chain: Option<&[String]>) -> Vec<Stage> {
    let Some(kinds) = chain else {
        return vec![
            Stage::Prepare,
            Stage::Extract,
            Stage::Derive,
            Stage::Evaluate,
        ];
    };
    let mut out: Vec<Stage> = Vec::new();
    for s in kinds.iter().filter_map(|k| Stage::of(k)) {
        if !out.contains(&s) {
            out.push(s);
        }
    }
    out
}

/// What a cut waits for: a reason's code (`waits_for_gold`,
/// `waits_for_reference`, `source_listing`…) and what it names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wait {
    pub reason: String,
    pub subject: Option<String>,
}

/// A step's run seen: its kind and whether it reported done.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seen {
    pub kind: String,
    pub done: bool,
}

/// A cut as its notification needs it (counts and names only).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CutState {
    pub dataset: String,
    pub cut: Option<NaiveDate>,
    /// `extracting`, `evaluating`, `done`, `failed`; none while only its
    /// schedule's fire waits (no cut opened yet).
    pub state: Option<String>,
    pub run: i32,
    pub scheduled: bool,
    pub fired_at: Option<DateTime<Utc>>,
    /// The kinds of its chain's steps, when kept.
    pub chain: Option<Vec<String>>,
    /// Its chain was handed to the orchestrator.
    pub started: bool,
    /// The steps whose runs were seen since it was opened, oldest first.
    pub seen: Vec<Seen>,
    /// A waiting refusal newer than any step seen, or a wait noted.
    pub wait: Option<Wait>,
    pub source: Option<String>,
    pub table: Option<String>,
    pub rows_read: Option<i64>,
    pub rows_loaded: Option<i64>,
    pub records: Option<i64>,
    /// Rows whose derived fields could not all be derived (decision 0114,
    /// amendment of 2026-12-27, ruling 7).
    pub not_derived: Option<i64>,
    /// Rules evaluated, those with findings, and the findings.
    pub rules: Option<(i64, i64, i64)>,
    pub failed_at: Option<String>,
    pub error: Option<String>,
    pub detail: Option<String>,
    /// The referenced dataset whose day's cut refused this one
    /// (`reference_cut_missing|_running|_failed`).
    pub reference: Option<String>,
    /// The request a person opened it by (`X-Request-Id`): its reference.
    pub request_id: Option<String>,
}

/// The refusal classes that mean "not yet": the cut goes on once they pass.
pub const WAITING: &[&str] = &[
    "reference_cut_running",
    "source_listing",
    "gold_not_installed",
    "lake_moving",
    "waits_for_gold",
    "waits_for_listing",
    "waits_for_reference",
    "waits_for_data_bucket",
    "waits_for_file",
];

/// Where a running cut is: its stage, its 1-based step, the stages' count.
pub fn position(c: &CutState) -> Option<(Stage, usize, usize)> {
    let stages = stages(c.chain.as_deref());
    let at = |s: Stage| stages.iter().position(|x| *x == s);
    let current = match c
        .seen
        .iter()
        .rev()
        .find_map(|s| Some((Stage::of(&s.kind)?, s.done)))
    {
        Some((stage, done)) => {
            let i = at(stage)?;
            if done && i + 1 < stages.len() {
                i + 1
            } else {
                i
            }
        }
        None if c.started => 0,
        None => return None,
    };
    Some((*stages.get(current)?, current + 1, stages.len()))
}

fn wait_words(language: Language, w: &Wait) -> String {
    let code = match w.reason.as_str() {
        "reference_cut_running" => "waits_for_reference",
        "source_listing" => "waits_for_listing",
        "gold_not_installed" => "waits_for_gold",
        other => other,
    };
    match (&w.subject, code) {
        (Some(s), "waits_for_reference") => text(
            language,
            "cut.wait.waits_for_reference_of",
            &[("subject", s.clone())],
        ),
        _ if super::has_text(&format!("cut.wait.{code}")) => {
            text(language, &format!("cut.wait.{code}"), &[])
        }
        _ => text(language, "cut.wait.waits_for_reference", &[]),
    }
}

fn progress(c: &CutState) -> Value {
    let pos = position(c);
    let stage = match (&c.wait, pos) {
        (Some(w), _) => both_with(100, |l| wait_words(l, w)),
        (None, Some((s, _, _))) => both(&format!("cut.stage.{}", s.word()), &[], 100),
        (None, None) => both("cut.stage.queued", &[], 100),
    };
    match pos {
        Some((_, step, steps)) => json!({ "stage": stage, "step": step, "steps": steps }),
        None => json!({ "stage": stage }),
    }
}

fn facts(c: &CutState, date: &str) -> Vec<Value> {
    let mut f = vec![fact("dataset", &c.dataset), fact("cut", date)];
    if let Some(s) = &c.source {
        f.push(fact("source", s));
    }
    if let Some(t) = &c.table {
        f.push(fact("table", t));
    }
    if c.run > 1 {
        f.push(fact("run", c.run));
    }
    if let Some(n) = c.rows_read {
        f.push(fact("rowsRead", n));
    }
    if let Some(n) = c.rows_loaded {
        f.push(fact("rowsLoaded", n));
    }
    if let Some(n) = c.records {
        f.push(fact("records", n));
    }
    if let Some(n) = c.not_derived {
        f.push(fact("notDerived", n));
    }
    if let Some((rules, failing, findings)) = c.rules {
        f.push(fact("rules", format!("{failing} / {rules}")));
        f.push(fact("findings", findings));
    }
    if let Some(e) = &c.error {
        f.push(fact("error", e));
    }
    if let Some(r) = &c.request_id {
        f.push(fact("requestId", r));
    }
    f
}

/// A reason's text cut where its cause ends and what to do begins: the
/// reasons are written «cause; what to do» (or «cause. What to do»), as
/// the cuts dialog's failure block reads them. Pure.
pub fn split_reason(text: &str) -> (String, Option<String>) {
    let cut = text.find("; ").map(|i| (i, 2)).or_else(|| {
        text.char_indices().find_map(|(i, ch)| {
            let rest = &text[i + ch.len_utf8()..];
            let next = rest.trim_start_matches(char::is_whitespace);
            let gap = rest.len() - next.len();
            (ch == '.' && gap > 0 && next.chars().next().is_some_and(char::is_uppercase))
                .then_some((i, 1 + gap))
        })
    });
    let Some((i, n)) = cut else {
        return (capital(text.trim()), None);
    };
    let (cause, todo) = (text[..i].trim(), text[i + n..].trim());
    if cause.is_empty() || todo.is_empty() {
        return (capital(text.trim()), None);
    }
    (capital(cause), Some(capital(todo)))
}

/// A sentence's first letter in capital, unless its first word is a name
/// (`detallado_operaciones`, `v1.2`), which stays as written.
fn capital(s: &str) -> String {
    let word = s.split(char::is_whitespace).next().unwrap_or_default();
    if word.contains(['_', '.']) || word.chars().any(|c| c.is_ascii_digit()) {
        return s.to_owned();
    }
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

/// The reason of a failed cut in one language, as the cuts dialog's
/// failure block words it (`cutFailure.ts`): a referenced dataset named, a
/// column silver lacks at derive, Iceberg's clock refusal; else the code's.
fn failure_reason(language: Language, c: &CutState, e: &str) -> String {
    if let Some(r) = c
        .reference
        .as_deref()
        .filter(|_| e.starts_with("reference_cut_"))
    {
        if super::has_text(&format!("why.{e}_of")) {
            return text(
                language,
                &format!("why.{e}_of"),
                &[("dataset", r.to_owned())],
            );
        }
    }
    if c.failed_at.as_deref() == Some("derive") && e == "column_not_found" {
        return reason(language, "derive_column_missing");
    }
    let detail = c.detail.as_deref().unwrap_or_default();
    // A set saying "stop the cut" on changed files: each file and its change.
    if e == "file_structure_changed" {
        if let Some(held) = held_files(detail) {
            if let [(file, change)] = held.as_slice() {
                return text(
                    language,
                    "why.file_structure_changed",
                    &[("file", file.clone()), ("change", change.clone())],
                );
            }
            let files: Vec<String> = held.iter().map(|(f, c)| format!("{f} ({c})")).collect();
            return text(
                language,
                "why.file_structure_changed_many",
                &[
                    ("count", held.len().to_string()),
                    ("files", files.join("; ")),
                ],
            );
        }
    }
    if let Some(table) = unreadable_table(detail) {
        return text(language, "why.table_metadata_broken", &[("table", table)]);
    }
    if detail.contains("Invalid update timestamp") && detail.contains("before last") {
        return reason(language, "lake_clock_behind");
    }
    reason(language, e)
}

/// The files a cut stopped on (`file A: CODE…; file B: CODE…`), each with
/// its change as written (the code, then what it names), if each reads.
pub fn held_files(detail: &str) -> Option<Vec<(String, String)>> {
    let parts: Vec<&str> = detail.split("; file ").collect();
    let mut out = Vec::with_capacity(parts.len());
    for (i, part) in parts.iter().enumerate() {
        let part = if i == 0 {
            part.strip_prefix("file ")?
        } else {
            part
        };
        let (file, change) = part.split_once(": ")?;
        let code_ok = change.split([' ', ':']).next().is_some_and(|c| {
            !c.is_empty() && c.chars().all(|x| x.is_ascii_lowercase() || x == '_')
        });
        if file.is_empty() || !code_ok {
            return None;
        }
        out.push((file.to_owned(), change.to_owned()));
    }
    Some(out)
}

/// The lake table whose metadata Trino could not read ("Error processing
/// metadata for table T"), if the words say so.
pub fn unreadable_table(detail: &str) -> Option<String> {
    let rest = detail
        .split("Error processing metadata for table ")
        .nth(1)?;
    let table: String = rest
        .chars()
        .take_while(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | '-'))
        .collect();
    let table = table.trim_end_matches('.').to_owned();
    (!table.is_empty()).then_some(table)
}

/// A failed cut's lines, laid out as the cuts dialog's failure block: the
/// step and the class on the head line, the cause, what to do, then the
/// engine's (or the files') words.
fn failure_lines(language: Language, c: &CutState) -> Vec<String> {
    let at = c.failed_at.as_deref().unwrap_or("other");
    let at = if super::has_text(&format!("cut.failedAt.{at}")) {
        at
    } else {
        "other"
    };
    let head = text(language, &format!("cut.failedAt.{at}"), &[]);
    let mut lines = Vec::new();
    match &c.error {
        Some(e) => {
            lines.push(format!("{head} · {e}"));
            let (cause, todo) = split_reason(&failure_reason(language, c, e));
            lines.push(format!("{cause}."));
            if let Some(todo) = todo {
                let todo = todo.trim_end_matches('.');
                lines.push(text(language, "cut.todo", &[("todo", format!("{todo}."))]));
            }
        }
        None => lines.push(format!("{head}.")),
    }
    if let Some(d) = c.detail.as_deref().filter(|d| !d.is_empty()) {
        let k = if at == "convert" {
            "cut.filesSaid"
        } else {
            "cut.engineSaid"
        };
        lines.push(text(language, k, &[("message", d.to_owned())]));
    }
    lines
}

fn detail(language: Language, c: &CutState, state: State) -> String {
    let mut lines = Vec::new();
    match state {
        State::Failed => lines.extend(failure_lines(language, c)),
        State::Done => match (c.records, c.rules) {
            (Some(r), Some((rules, failing, findings))) => lines.push(text(
                language,
                "cut.evaluated",
                &[
                    ("records", r.to_string()),
                    ("rules", rules.to_string()),
                    ("failing", failing.to_string()),
                    ("findings", findings.to_string()),
                ],
            )),
            (Some(r), None) => lines.push(text(
                language,
                "cut.evaluatedOnly",
                &[("records", r.to_string())],
            )),
            _ => {}
        },
        State::Running | State::Notice => {}
    }
    if let (Some(rows), Some(loaded), State::Running | State::Done) =
        (c.rows_read.or(c.rows_loaded), c.rows_loaded, state)
    {
        lines.push(text(
            language,
            "cut.read",
            &[("rows", rows.to_string()), ("loaded", loaded.to_string())],
        ));
    }
    let how = if c.scheduled {
        "cut.scheduled"
    } else {
        "cut.manual"
    };
    lines.push(text(language, how, &[("run", c.run.max(1).to_string())]));
    lines.join("\n\n")
}

/// The cut's notification; none without a date.
pub fn notice(c: &CutState) -> Option<Notice> {
    let date = c.cut?.to_string();
    let state = match c.state.as_deref() {
        Some("done") => State::Done,
        Some("failed") => State::Failed,
        _ => State::Running,
    };
    let title_key = match state {
        State::Done => "cut.done",
        State::Failed => "cut.failed",
        State::Running | State::Notice => "cut.running",
    };
    let values = [("dataset", c.dataset.clone()), ("cut", date.clone())];
    let mut b = body(
        state,
        both(title_key, &values, 200),
        audience(VIEW, &format!("pipeline/{}", c.dataset)),
    );
    b["detail"] = both_with(2000, |l| detail(l, c, state));
    if state == State::Running {
        b["progress"] = progress(c);
    }
    b["facts"] = Value::Array(facts(c, &date));
    b["link"] = json!(format!("/apps/quality?runs={}", c.dataset));
    let finished = state != State::Running;
    Some(Notice {
        key: key("cut", &[&c.dataset, &date]),
        body: b,
        version: finished.then(|| version(c)),
        // A fire that only waited and never opened its cut leaves nothing.
        removable: c.state.is_none(),
    })
}

/// What identifies a finished cut's state: its state, run and when fired.
pub fn version(c: &CutState) -> String {
    format!(
        "{}:{}:{}",
        c.state.as_deref().unwrap_or("-"),
        c.run,
        c.fired_at.map(|t| t.timestamp()).unwrap_or_default()
    )
}

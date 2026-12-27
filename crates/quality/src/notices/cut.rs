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
    f
}

fn detail(language: Language, c: &CutState, state: State) -> String {
    let mut lines = Vec::new();
    match state {
        State::Failed => {
            let at = c.failed_at.as_deref().unwrap_or("other");
            let at = if super::has_text(&format!("cut.failedAt.{at}")) {
                at
            } else {
                "other"
            };
            let head = text(language, &format!("cut.failedAt.{at}"), &[]);
            match (&c.error, &c.reference) {
                (Some(e), Some(r))
                    if e.starts_with("reference_cut_")
                        && super::has_text(&format!("why.{e}_of")) =>
                {
                    let why = text(language, &format!("why.{e}_of"), &[("dataset", r.clone())]);
                    lines.push(format!("{head}: {why}."));
                }
                (Some(e), _) => lines.push(format!("{head}: {}.", reason(language, e))),
                (None, _) => lines.push(format!("{head}.")),
            }
            if let Some(d) = c.detail.as_deref().filter(|d| !d.is_empty()) {
                let k = if at == "convert" {
                    "cut.filesSaid"
                } else {
                    "cut.engineSaid"
                };
                lines.push(text(language, k, &[("message", d.to_owned())]));
            }
        }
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

//! A series' loads out of range (decision 0115): one notice per series
//! (`quality:load-anomaly:<source>:<table>`), for whoever may view the
//! source, linked to its loads' page. Made from the rows the watch kept:
//! its newest load out of range still open (with how many are open), or
//! its newest load when that started the baseline again (a level shift),
//! and its newest load's other measures out of range (the share of rows
//! rejected, the duration). Removed once none is left (decided, a normal
//! load after, the source deleted). Only loads judged while the source
//! told the bell (`notify.bell`) count. Names, counts and times only.

use chrono::NaiveDate;
use serde_json::{json, Value};
use texts::Language;

use super::{audience, body, both_with, fact, key, text, Notice, State};

/// A series' rows out of range.
#[derive(Debug, Clone, PartialEq)]
pub struct RowsNews {
    pub dataset: String,
    pub cut: NaiveDate,
    pub loaded: i64,
    pub low: Option<f64>,
    pub high: Option<f64>,
    /// `up`, `down` or `zero`.
    pub direction: String,
    pub level_shift: bool,
}

/// One of the series' newest load's other measures out of range.
#[derive(Debug, Clone, PartialEq)]
pub struct MeasureNews {
    /// `rejected_share` or `duration`.
    pub measure: String,
    pub dataset: String,
    pub cut: NaiveDate,
    /// A share (0 to 1), or milliseconds.
    pub value: f64,
    pub high: Option<f64>,
    pub level_shift: bool,
}

/// What a series has to tell.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SeriesNews {
    pub source: String,
    pub table: String,
    /// Its loads out of range still open.
    pub open: i64,
    pub rows: Option<RowsNews>,
    pub measures: Vec<MeasureNews>,
}

fn whole(n: f64) -> String {
    format!("{:.0}", n.max(0.0))
}

fn one_decimal(n: f64) -> String {
    format!("{:.1}", n.max(0.0))
}

fn rows_line(language: Language, r: &RowsNews) -> String {
    let direction = text(language, &format!("load.direction.{}", r.direction), &[]);
    let range = match (r.low, r.high) {
        (Some(lo), Some(hi)) => text(
            language,
            "load.range",
            &[("low", whole(lo)), ("high", whole(hi))],
        ),
        _ => String::new(),
    };
    let mut line = text(
        language,
        "load.rows",
        &[
            ("cut", r.cut.to_string()),
            ("dataset", r.dataset.clone()),
            ("loaded", r.loaded.to_string()),
            ("direction", direction),
            ("range", range),
        ],
    );
    if r.level_shift {
        line.push(' ');
        line.push_str(&text(language, "load.shift", &[]));
    }
    line
}

fn measure_line(language: Language, m: &MeasureNews) -> Option<String> {
    let (key, value, high) = match m.measure.as_str() {
        "rejected_share" => (
            "rejected",
            one_decimal(m.value * 100.0),
            m.high.map(|h| one_decimal(h * 100.0)),
        ),
        "duration" => (
            "duration",
            one_decimal(m.value / 60_000.0),
            m.high.map(|h| one_decimal(h / 60_000.0)),
        ),
        _ => return None,
    };
    let range = high
        .map(|h| text(language, &format!("load.{key}Range"), &[("high", h)]))
        .unwrap_or_default();
    let mut line = text(
        language,
        &format!("load.{key}"),
        &[
            ("cut", m.cut.to_string()),
            ("dataset", m.dataset.clone()),
            ("value", value),
            ("range", range),
        ],
    );
    if m.level_shift {
        line.push(' ');
        line.push_str(&text(language, "load.shift", &[]));
    }
    Some(line)
}

fn detail(language: Language, s: &SeriesNews) -> String {
    let mut lines = Vec::new();
    if let Some(r) = &s.rows {
        lines.push(rows_line(language, r));
    }
    lines.extend(s.measures.iter().filter_map(|m| measure_line(language, m)));
    if s.open > 0 {
        lines.push(text(
            language,
            "load.open",
            &[("count", s.open.to_string())],
        ));
    }
    lines.join("\n\n")
}

/// The series' notice; none when it has nothing to tell.
pub fn load(s: &SeriesNews) -> Option<Notice> {
    let measures: Vec<&MeasureNews> = s
        .measures
        .iter()
        .filter(|m| matches!(m.measure.as_str(), "rejected_share" | "duration"))
        .collect();
    if s.rows.is_none() && measures.is_empty() {
        return None;
    }
    let values = [("table", s.table.clone()), ("source", s.source.clone())];
    let title = both_with(200, |l| text(l, "load.title", &values));
    let mut b = body(
        State::Notice,
        title,
        audience(crate::source_api::VIEW, &format!("source/{}", s.source)),
    );
    b["detail"] = both_with(2000, |l| detail(l, s));
    let mut facts = vec![fact("source", &s.source), fact("table", &s.table)];
    if let Some(r) = &s.rows {
        facts.push(fact("dataset", &r.dataset));
        facts.push(fact("cut", r.cut));
        facts.push(fact("rowsLoaded", r.loaded));
    } else if let Some(m) = measures.first() {
        facts.push(fact("dataset", &m.dataset));
        facts.push(fact("cut", m.cut));
    }
    b["facts"] = Value::Array(facts);
    b["link"] = json!(format!("/apps/quality/sources/{}/monitoring", s.source));
    Some(Notice {
        key: key("load-anomaly", &[&s.source, &s.table]),
        body: b,
        version: None,
        removable: true,
    })
}

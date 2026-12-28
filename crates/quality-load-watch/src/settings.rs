//! A source's monitoring settings: the `monitoring:` section of
//! `catalog/sources/<source>.yaml`, the source's defaults and each table's
//! (or files set's) overrides. Read with every field optional; written
//! back in one fixed order, so an edit's diff is the edit.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The most a table's or set's name may be.
pub const MAX_NAME: usize = 256;
/// The most overrides one source holds.
pub const MAX_TABLES: usize = 500;

/// How one series is judged.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Rules {
    /// Whether its loads are judged at all.
    pub enabled: bool,
    /// `k`: a load is out of range beyond ±k robust deviations.
    pub sensitivity: f64,
    /// One baseline per weekday instead of one for all.
    pub weekly_seasonality: bool,
    /// Loads learned before any is judged.
    pub warmup_runs: u32,
    /// The band is never narrower than this share of the expected value
    /// (each side): a very stable series does not alert on a tiny change.
    pub min_relative_band: f64,
    /// A load of no row is normal (else always out of range). `None`
    /// until resolved for a series ([`Settings::rules_of`]): the default
    /// then depends on the series ([`Series::zero_is_normal`]); an
    /// unresolved `None` is read as `false`.
    pub zero_is_normal: Option<bool>,
}

impl Rules {
    /// Whether a load of no row is normal, as resolved.
    pub fn zero_normal(&self) -> bool {
        self.zero_is_normal.unwrap_or(false)
    }
}

/// What kind of series a load belongs to, for the defaults that depend on
/// it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Series {
    /// A table read whole or by its rows (a SQL source's table, or a files
    /// set loaded `snapshot`/`replace`): a load of no row is unusual.
    #[default]
    Rows,
    /// A files set whose load brings only the files not loaded yet
    /// (`incremental`, `upsert`): a cut with no new file loads no row, as
    /// it should.
    NewFiles,
}

impl Series {
    /// The series' default for `zero_is_normal`.
    pub fn zero_is_normal(self) -> bool {
        matches!(self, Series::NewFiles)
    }
}

/// Where a series' `zero_is_normal` comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ZeroFrom {
    /// The table's (or set's) own override.
    Table,
    /// The source's setting.
    Source,
    /// Neither: the series' default.
    Default,
}

impl Default for Rules {
    fn default() -> Self {
        Self {
            enabled: true,
            sensitivity: 3.0,
            weekly_seasonality: false,
            warmup_runs: 5,
            min_relative_band: 0.10,
            zero_is_normal: None,
        }
    }
}

/// Where a load out of range is told.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Notify {
    /// The alert mailboxes (Grafana's `load_anomaly`).
    pub mail: bool,
    /// The platform's bell, for whoever may view the source.
    pub bell: bool,
}

impl Default for Notify {
    fn default() -> Self {
        Self {
            mail: true,
            bell: true,
        }
    }
}

impl Notify {
    /// As the log line names it: `mail,bell`, `mail`, `bell` or `none`.
    pub fn label(self) -> &'static str {
        match (self.mail, self.bell) {
            (true, true) => "mail,bell",
            (true, false) => "mail",
            (false, true) => "bell",
            (false, false) => "none",
        }
    }
}

/// Which of a load's other measures are watched (decision 0115,
/// amendment of 2026-12-25): the share of rows rejected (files loads) and
/// the duration. Both by default; judged with the source's rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Measures {
    pub rejected_share: bool,
    pub duration: bool,
}

impl Default for Measures {
    fn default() -> Self {
        Self {
            rejected_share: true,
            duration: true,
        }
    }
}

/// Some of [`Rules`], over the source's.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Overrides {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sensitivity: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weekly_seasonality: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warmup_runs: Option<u32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "share_opt"
    )]
    pub min_relative_band: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zero_is_normal: Option<bool>,
}

/// A source's settings: its rules, where it tells, and each table's.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Settings {
    pub rules: Rules,
    pub notify: Notify,
    /// The other measures watched.
    pub measures: Measures,
    /// By table (`DMTransaccional.dbo.DetalladoOperaciones`) or files set.
    pub tables: BTreeMap<String, Overrides>,
}

impl Settings {
    /// The rules of `table`, a series of kind `series`: the source's,
    /// with its overrides; `zero_is_normal` always resolved (the table's,
    /// else the source's, else the series' default).
    pub fn rules_of(&self, table: &str, series: Series) -> Rules {
        let mut r = self.rules;
        if let Some(o) = self.tables.get(table) {
            apply(&mut r, o);
        }
        r.zero_is_normal = Some(self.zero_of(table, series).0);
        r
    }

    /// `table`'s `zero_is_normal` and where it comes from.
    pub fn zero_of(&self, table: &str, series: Series) -> (bool, ZeroFrom) {
        if let Some(v) = self.tables.get(table).and_then(|o| o.zero_is_normal) {
            return (v, ZeroFrom::Table);
        }
        match self.rules.zero_is_normal {
            Some(v) => (v, ZeroFrom::Source),
            None => (series.zero_is_normal(), ZeroFrom::Default),
        }
    }
}

fn apply(r: &mut Rules, o: &Overrides) {
    if let Some(v) = o.enabled {
        r.enabled = v;
    }
    if let Some(v) = o.sensitivity {
        r.sensitivity = v;
    }
    if let Some(v) = o.weekly_seasonality {
        r.weekly_seasonality = v;
    }
    if let Some(v) = o.warmup_runs {
        r.warmup_runs = v;
    }
    if let Some(v) = o.min_relative_band {
        r.min_relative_band = v;
    }
    if let Some(v) = o.zero_is_normal {
        r.zero_is_normal = Some(v);
    }
}

/// The section as written: every field optional.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Section {
    enabled: Option<bool>,
    sensitivity: Option<f64>,
    weekly_seasonality: Option<bool>,
    warmup_runs: Option<u32>,
    #[serde(default, deserialize_with = "share_opt")]
    min_relative_band: Option<f64>,
    zero_is_normal: Option<bool>,
    #[serde(default)]
    notify: Notify,
    #[serde(default)]
    measures: Measures,
    #[serde(default)]
    tables: BTreeMap<String, Overrides>,
}

/// A share as a number (`0.1`) or a percentage (`"10%"`).
#[derive(Deserialize)]
#[serde(untagged)]
enum Share {
    Number(f64),
    Text(String),
}

fn share_opt<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<f64>, D::Error> {
    let v: Option<Share> = Option::deserialize(d)?;
    v.map(|s| match s {
        Share::Number(n) => Ok(n),
        Share::Text(t) => t
            .trim()
            .strip_suffix('%')
            .and_then(|n| n.trim().parse::<f64>().ok())
            .map(|n| n / 100.0)
            .ok_or_else(|| serde::de::Error::custom("not a share: 0.1 or \"10%\"")),
    })
    .transpose()
}

/// A source's document as the catalog holds it: `monitoring:`, and the
/// source's quality dashboard's check (quality decision 0116), read by
/// quality itself, not here.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    #[serde(default)]
    monitoring: Option<Section>,
    #[serde(default, rename = "dashboard")]
    _dashboard: Option<serde::de::IgnoredAny>,
}

/// Why a section is refused, by field.
fn check_rules(at: &str, o: &Overrides) -> Result<(), String> {
    if let Some(k) = o.sensitivity {
        if !(k.is_finite() && (0.5..=50.0).contains(&k)) {
            return Err(format!("{at}sensitivity: from 0.5 to 50"));
        }
    }
    if let Some(n) = o.warmup_runs {
        if !(1..=100).contains(&n) {
            return Err(format!("{at}warmup_runs: from 1 to 100"));
        }
    }
    if let Some(s) = o.min_relative_band {
        if !(s.is_finite() && (0.0..=1.0).contains(&s)) {
            return Err(format!("{at}min_relative_band: from 0 to 1 (0 % to 100 %)"));
        }
    }
    Ok(())
}

/// Whether `name` may be a table's or set's name here: printable, no
/// line break, at most [`MAX_NAME`].
fn valid_table(name: &str) -> bool {
    !name.trim().is_empty() && name.len() <= MAX_NAME && !name.chars().any(char::is_control)
}

/// The settings `yaml` holds (`monitoring:` of a source's document; the
/// defaults for an empty or absent one), or why not.
pub fn parse(yaml: Option<&str>) -> Result<Settings, String> {
    let text = yaml.unwrap_or_default();
    let doc: Document = if text.trim().is_empty() {
        Document::default()
    } else {
        serde_saphyr::from_str(text).map_err(|e| format!("monitoring: {}", first_line(&e)))?
    };
    let Some(s) = doc.monitoring else {
        return Ok(Settings::default());
    };
    let own = Overrides {
        enabled: s.enabled,
        sensitivity: s.sensitivity,
        weekly_seasonality: s.weekly_seasonality,
        warmup_runs: s.warmup_runs,
        min_relative_band: s.min_relative_band,
        zero_is_normal: s.zero_is_normal,
    };
    check_rules("monitoring.", &own)?;
    if s.tables.len() > MAX_TABLES {
        return Err(format!("monitoring.tables: at most {MAX_TABLES}"));
    }
    for (name, o) in &s.tables {
        if !valid_table(name) {
            return Err("monitoring.tables: not a table's name".into());
        }
        check_rules(&format!("monitoring.tables.{name}."), o)?;
    }
    let mut rules = Rules::default();
    apply(&mut rules, &own);
    Ok(Settings {
        rules,
        notify: s.notify,
        measures: s.measures,
        tables: s.tables,
    })
}

fn first_line(e: &impl std::fmt::Display) -> String {
    e.to_string().lines().next().unwrap_or_default().to_string()
}

/// A number as YAML writes it: without a needless fraction.
fn number(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{n:.0}")
    } else {
        format!("{n}")
    }
}

/// A key as YAML reads it back: JSON-quoted (YAML reads JSON strings).
fn key(name: &str) -> String {
    let mut out = String::from("\"");
    for c in name.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn overrides_lines(o: &Overrides, indent: &str, out: &mut String) {
    let mut line = |k: &str, v: String| out.push_str(&format!("{indent}{k}: {v}\n"));
    if let Some(v) = o.enabled {
        line("enabled", v.to_string());
    }
    if let Some(v) = o.sensitivity {
        line("sensitivity", number(v));
    }
    if let Some(v) = o.weekly_seasonality {
        line("weekly_seasonality", v.to_string());
    }
    if let Some(v) = o.warmup_runs {
        line("warmup_runs", v.to_string());
    }
    if let Some(v) = o.min_relative_band {
        line("min_relative_band", number(v));
    }
    if let Some(v) = o.zero_is_normal {
        line("zero_is_normal", v.to_string());
    }
}

/// `s` as a source's document: `monitoring:` with every field set (but
/// `measures` when both are on), in one order (`zero_is_normal` only when the source sets it: else each series'
/// default); [`parse`] reads it back as `s`.
pub fn write(s: &Settings) -> String {
    let r = s.rules;
    let own = Overrides {
        enabled: Some(r.enabled),
        sensitivity: Some(r.sensitivity),
        weekly_seasonality: Some(r.weekly_seasonality),
        warmup_runs: Some(r.warmup_runs),
        min_relative_band: Some(r.min_relative_band),
        zero_is_normal: r.zero_is_normal,
    };
    let mut out = String::from("monitoring:\n");
    overrides_lines(&own, "  ", &mut out);
    out.push_str(&format!(
        "  notify:\n    mail: {}\n    bell: {}\n",
        s.notify.mail, s.notify.bell
    ));
    // Written only when one is off: documents saved before stay the same.
    if s.measures != Measures::default() {
        out.push_str(&format!(
            "  measures:\n    rejected_share: {}\n    duration: {}\n",
            s.measures.rejected_share, s.measures.duration
        ));
    }
    if !s.tables.is_empty() {
        out.push_str("  tables:\n");
        for (name, o) in &s.tables {
            if *o == Overrides::default() {
                out.push_str(&format!("    {}: {{}}\n", key(name)));
                continue;
            }
            out.push_str(&format!("    {}:\n", key(name)));
            overrides_lines(o, "      ", &mut out);
        }
    }
    out
}

/// Checks a whole settings value as [`parse`] would its text.
pub fn check(s: &Settings) -> Result<(), String> {
    parse(Some(&write(s))).map(|_| ())
}

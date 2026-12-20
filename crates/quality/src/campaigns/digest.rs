//! A campaign's e-mail to one owner (decision 0098, ruling 6), in
//! Spanish from the texts: the campaign's name, goal and dates, the
//! owner's own numbers (the score with its band, open, closed and
//! overdue findings, progress toward the goal) and a button to
//! `qd-owners-es` filtered to the campaign, through the sign-in, or to
//! activate a pending account first (ruling 7). Aggregates only: never a
//! client's identifier or value.

use chrono::NaiveDate;
use texts::Language;

use super::{Campaign, Goal};
use crate::campaigns::schedule::Occasion;
use crate::mapping::Words;

/// The owners' dashboard, under the BI module's web path `/bi` (its
/// `route.path`; `bi-superset` is the module's name, not its path).
pub const DASHBOARD_PATH: &str = "/bi/superset/dashboard/qd-owners-es/";
/// Its campaign filter, on the campaign's name.
pub const CAMPAIGN_FILTER: &str = "NATIVE_FILTER-campaign";

/// An e-mail as the mail port renders it: both parts come from it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Digest {
    pub to: String,
    pub subject: String,
    pub badge: String,
    pub title: String,
    pub paragraphs: Vec<String>,
    /// Label and value.
    pub facts: Vec<(String, String)>,
    /// Label and link.
    pub button: (String, String),
    pub footer: String,
}

/// An owner's numbers in a campaign, every dataset together, at each
/// one's latest evaluated cut.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Numbers {
    pub clients: i64,
    /// 100 × the clients' mean record ICD, if any client was measured.
    pub score: Option<f64>,
    pub open_at_start: i64,
    pub closed: i64,
    pub open: i64,
    pub overdue: i64,
}

impl Numbers {
    /// The share of the findings open at the start now closed, in %.
    pub fn closed_share(&self) -> f64 {
        if self.open_at_start <= 0 {
            return 100.0;
        }
        100.0 * self.closed.min(self.open_at_start) as f64 / self.open_at_start as f64
    }

    /// Whether the goal is met.
    pub fn meets(&self, goal: Goal) -> bool {
        match goal {
            Goal::ClosePercent { target } => self.closed_share() >= target,
            Goal::ScoreAtLeast { target } => self.score.is_some_and(|s| s >= target),
        }
    }
}

fn tr(key: &str, values: &[(&str, String)]) -> String {
    texts::text_in(Language::Es, key, values)
}

/// A word of the entity's, filled (decision 0112); empty if not.
fn word(w: &Option<String>) -> String {
    w.clone().unwrap_or_default()
}

fn day(d: NaiveDate) -> String {
    d.format("%d/%m/%Y").to_string()
}

fn number(n: f64) -> String {
    format!("{n:.1}").replace('.', ",")
}

/// The score's band (decision 0095): red below 80, amber below 95.
fn band(score: f64) -> String {
    let key = if score < 80.0 {
        "quality.campaign.band.red"
    } else if score < 95.0 {
        "quality.campaign.band.amber"
    } else {
        "quality.campaign.band.green"
    };
    tr(key, &[])
}

fn goal_text(goal: Goal) -> String {
    let target = number(goal.target());
    match goal {
        Goal::ClosePercent { .. } => {
            tr("quality.campaign.goal.closePercent", &[("target", target)])
        }
        Goal::ScoreAtLeast { .. } => {
            tr("quality.campaign.goal.scoreAtLeast", &[("target", target)])
        }
    }
}

/// `raw` as a rison string, quoted.
fn rison(raw: &str) -> String {
    format!("'{}'", raw.replace('!', "!!").replace('\'', "!'"))
}

/// `raw` percent-encoded for a query value.
fn encoded(raw: &str) -> String {
    raw.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// The dashboard's path, its campaign filter set to `name`.
pub fn dashboard_path(name: &str) -> String {
    let v = rison(name);
    let filters = format!(
        "({CAMPAIGN_FILTER}:(extraFormData:(filters:!((col:campaign_name,op:IN,val:!({v})))),\
         filterState:(label:{v},validateStatus:!f,value:!({v})),id:{CAMPAIGN_FILTER},ownState:()))"
    );
    format!("{DASHBOARD_PATH}?native_filters={}", encoded(&filters))
}

/// The e-mail of `occasion` to `to`, with the owner's `numbers` (none
/// before a cut was evaluated in the campaign) and `link`, an activation
/// link when the account is still pending; `words`, the entity's in
/// Spanish (decision 0112).
pub fn digest(
    c: &Campaign,
    occasion: Occasion,
    to: &str,
    numbers: Option<Numbers>,
    link: Link,
    words: &Words,
) -> Digest {
    let name = ("name", c.name.clone());
    let dates = [
        name.clone(),
        ("start", day(c.starts_on)),
        ("end", day(c.ends_on)),
        ("goal", goal_text(c.goal)),
    ];
    let (subject, intro) = match occasion {
        Occasion::Start => (
            "quality.campaign.subject.start",
            "quality.campaign.intro.start",
        ),
        Occasion::Reminder => (
            "quality.campaign.subject.reminder",
            "quality.campaign.intro.reminder",
        ),
        Occasion::Scheduled | Occasion::Cut => (
            "quality.campaign.subject.progress",
            "quality.campaign.intro.progress",
        ),
    };
    let mut paragraphs = vec![tr(intro, &dates)];
    let facts = match numbers {
        Some(n) => facts(c.goal, n),
        None => {
            paragraphs.push(tr("quality.campaign.noNumbers", &[]));
            Vec::new()
        }
    };
    let button = match link {
        Link::Dashboard(url) => (tr("quality.campaign.button.dashboard", &[]), url),
        Link::Activation(url) => {
            paragraphs.push(tr("quality.campaign.activation", &[]));
            (tr("quality.campaign.button.activate", &[]), url)
        }
    };
    Digest {
        to: to.to_string(),
        subject: tr(subject, &dates),
        badge: tr("quality.campaign.badge", &[]),
        title: c.name.clone(),
        paragraphs,
        facts,
        button,
        footer: tr(
            "quality.campaign.footer",
            &[("records", word(&words.records))],
        ),
    }
}

/// A delegate's copy of `d` (decision 0098, the ruling of 2026-12-07): to
/// `to`, saying whose numbers they are and until when, its button the
/// dashboard (the delegate's account is not the owner's: no activation).
pub fn delegate_copy(
    d: &Digest,
    to: &str,
    owner: &str,
    until: NaiveDate,
    dashboard: String,
    words: &Words,
) -> Digest {
    let activation = tr("quality.campaign.activation", &[]);
    let note = tr(
        "quality.campaign.delegateCopy",
        &[
            ("owner", owner.to_string()),
            ("ownerWord", word(&words.owner)),
            ("until", day(until)),
        ],
    );
    let mut paragraphs: Vec<String> = d
        .paragraphs
        .iter()
        .filter(|p| **p != activation)
        .cloned()
        .collect();
    paragraphs.insert(paragraphs.len().min(1), note);
    Digest {
        to: to.to_string(),
        paragraphs,
        button: (tr("quality.campaign.button.dashboard", &[]), dashboard),
        ..d.clone()
    }
}

/// Where the e-mail's button goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Link {
    Dashboard(String),
    Activation(String),
}

fn facts(goal: Goal, n: Numbers) -> Vec<(String, String)> {
    let label = |k: &str| tr(&format!("quality.campaign.fact.{k}"), &[]);
    let score = match n.score {
        Some(s) => tr(
            "quality.campaign.scoreValue",
            &[("score", number(s)), ("band", band(s))],
        ),
        None => tr("quality.campaign.noScore", &[]),
    };
    let progress = match goal {
        Goal::ClosePercent { target } => tr(
            "quality.campaign.progress.closePercent",
            &[
                ("share", number(n.closed_share())),
                ("target", number(target)),
            ],
        ),
        Goal::ScoreAtLeast { target } => tr(
            "quality.campaign.progress.scoreAtLeast",
            &[
                ("score", n.score.map(number).unwrap_or_else(|| "—".into())),
                ("target", number(target)),
            ],
        ),
    };
    let met = if n.meets(goal) { "met" } else { "notMet" };
    vec![
        (label("score"), score),
        (label("open"), n.open.to_string()),
        (label("closed"), n.closed.to_string()),
        (label("overdue"), n.overdue.to_string()),
        (
            label("progress"),
            format!(
                "{progress} · {}",
                tr(&format!("quality.campaign.{met}"), &[])
            ),
        ),
    ]
}

#[cfg(test)]
#[path = "digest_tests.rs"]
mod tests;

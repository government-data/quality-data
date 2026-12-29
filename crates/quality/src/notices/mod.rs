//! Quality's notifications in the platform's bell (core decision 0113,
//! slice 3). One notification per operation, keyed `quality:<kind>:<rest>`
//! and upserted as the operation advances: a cut from its chain's start to
//! its end ([`cut`]), a files source's failed listing and files whose
//! structure changed ([`files`]), deletions in the background, configuration
//! releases waiting for approval and campaign sends ([`ops`]), a
//! source's loads out of range ([`loads`]) and two sources on one engine
//! ([`engines`]).
//!
//! Each producer is a pure function from the operation's state (read from
//! the module's tables by [`read`]) to the notification's body, or none.
//! [`reconcile`] compares what they give with what the core was last told
//! (`quality.notifications_sent`, by digest) and sends only the changes:
//! the same state twice sends nothing, a failed call is tried again at the
//! next round, and a notification whose subject is gone (a release
//! approved, a changed file accepted) is removed once. Texts come in both
//! languages from the server's catalog (`quality.notifications.*`);
//! names, counts and codes only, never a value of the data (but the
//! engine's one-line message on a failed cut, as the cuts' dialog shows
//! it, decision of 2026-12-07).

pub mod cut;
pub mod engines;
pub mod files;
pub mod loads;
pub mod ops;
pub mod read;
pub mod reconcile;

#[cfg(test)]
mod tests;

use serde_json::{json, Value};
use texts::Language;

/// The longest key the core takes.
pub const MAX_KEY: usize = 200;

/// One notification as quality wants it now.
#[derive(Debug, Clone, PartialEq)]
pub struct Notice {
    /// `quality:<kind>:<rest>`.
    pub key: String,
    /// The `PUT /v1/notifications/{key}` body.
    pub body: Value,
    /// What the operation's state was, for a finished one: the next round
    /// skips reading it again while it is the same.
    pub version: Option<String>,
    /// Removed from the bell once quality no longer wants it (its subject
    /// is gone); else left to the core's retention.
    pub removable: bool,
}

/// A notification's state in the core's words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Running,
    Done,
    Failed,
    Notice,
}

impl State {
    pub fn word(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Notice => "notice",
        }
    }
}

/// `quality:<kind>:<part>:<part>…`: every character the core does not take
/// as `~` and its hex, at most [`MAX_KEY`].
pub fn key(kind: &str, parts: &[&str]) -> String {
    let mut out = format!("quality:{kind}");
    for part in parts {
        out.push(':');
        for b in part.bytes() {
            if b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-') {
                out.push(char::from(b));
            } else {
                out.push_str(&format!("~{b:02X}"));
            }
        }
    }
    if out.len() > MAX_KEY {
        out.truncate(MAX_KEY);
    }
    out
}

/// The text of `key` (under `quality.notifications.`) in one language.
pub fn text(language: Language, key: &str, values: &[(&str, String)]) -> String {
    texts::text_in(language, &format!("quality.notifications.{key}"), values)
}

/// Whether the catalog has `key` (under `quality.notifications.`).
pub fn has_text(key: &str) -> bool {
    let full = format!("quality.notifications.{key}");
    texts::text_in(Language::Es, &full, &[]) != full
}

/// `{es, en}` of `key`, each cut to `max` characters.
pub fn both(key: &str, values: &[(&str, String)], max: usize) -> Value {
    json!({
        "es": clip(&text(Language::Es, key, values), max),
        "en": clip(&text(Language::En, key, values), max),
    })
}

/// `{es, en}` from a function of the language, each cut to `max`.
pub fn both_with(max: usize, f: impl Fn(Language) -> String) -> Value {
    json!({ "es": clip(&f(Language::Es), max), "en": clip(&f(Language::En), max) })
}

/// At most `max` characters, the last one `…` when cut.
pub fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_owned();
    }
    let mut t: String = s.chars().take(max.saturating_sub(1)).collect();
    t.push('…');
    t
}

/// A fact's value as the core takes it: one line of plain text (controls
/// to spaces, no tag, no Markdown link), at most 300 characters.
pub fn fact_value(v: &str) -> String {
    let line: String = v
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .replace('<', "‹")
        .replace("](", "] (");
    clip(line.trim(), 300)
}

/// A fact: its label (`fact.<name>`) in both languages and its value.
pub fn fact(name: &str, value: impl ToString) -> Value {
    json!({
        "label": both(&format!("fact.{name}"), &[], 60),
        "value": fact_value(&value.to_string()),
    })
}

/// The audience: whoever may do `action` on `resource`.
pub fn audience(action: &str, resource: &str) -> Value {
    json!({ "action": action, "resource": resource })
}

/// The audience of whoever may do every one of `all` (`action`,
/// `resource`): a notification naming two subjects is for whoever may see
/// both (core feature `notification-audience-all`); a core without it
/// refuses it, and [`older_audience`] is sent instead.
pub fn audience_all(all: &[(&str, &str)]) -> Value {
    let all: Vec<Value> = all.iter().map(|(a, r)| audience(a, r)).collect();
    json!({ "all": all })
}

/// What a core without "all of" audiences is told instead of
/// `audience`: its one action on the resources' common kind (`source/a`
/// and `source/b` → `source/*`), the audience before 2026-12-28; none
/// when it is not an "all of" of one action and one kind.
pub fn older_audience(audience: &Value) -> Option<Value> {
    let all = audience.get("all")?.as_array()?;
    let mut action: Option<&str> = None;
    let mut kind: Option<&str> = None;
    for p in all {
        let a = p.get("action")?.as_str()?;
        let r = p.get("resource")?.as_str()?;
        let k = &r[..=r.find('/')?];
        if action.is_some_and(|x| x != a) || kind.is_some_and(|x| x != k) {
            return None;
        }
        action = Some(a);
        kind = Some(k);
    }
    Some(self::audience(action?, &format!("{}*", kind?)))
}

/// What every body carries; the rest (`detail`, `progress`, `facts`,
/// `link`) is added by each producer.
pub fn body(state: State, title: Value, audience: Value) -> Value {
    json!({ "state": state.word(), "title": title, "audience": audience })
}

/// The lower-case hex SHA-256 of a body, as `notifications_sent` keeps it.
pub fn digest(body: &Value) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(body.to_string().as_bytes()))
}

/// A failure's reason in one language: the catalog's words for `code`, or
/// the code itself.
pub fn reason(language: Language, code: &str) -> String {
    let key = format!("why.{code}");
    if has_text(&key) {
        text(language, &key, &[])
    } else {
        text(language, "cut.unknownWhy", &[("code", code.to_owned())])
    }
}

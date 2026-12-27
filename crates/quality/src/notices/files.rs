//! A files source's notifications. A listing is told only when it fails
//! (`quality:files-listing:<source>`, `failed`, removed once a later one
//! succeeds): a listing takes seconds, its start is not kept, and one
//! notification per listing (the daily one, every cut's, every file's
//! event) would fill the bell with nothing to do; a conversion that fails
//! fails its cut, whose notification says it. Files whose structure changed
//! (`quality:file-changed:<source>:<set>`, `notice`, removed once every such
//! file of the set was accepted or discarded) are for whoever manages the
//! source, linked to its sets.

use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use texts::Language;

use super::{audience, body, both, both_with, fact, key, reason, text, Notice, State};

/// A failed listing of a files source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListingFailed {
    pub source: String,
    pub error: String,
    pub listed_at: DateTime<Utc>,
}

/// The listing's notification.
pub fn listing(l: &ListingFailed) -> Notice {
    let values = [("source", l.source.clone())];
    let mut b = body(
        State::Failed,
        both("listing.failed", &values, 200),
        audience(crate::source_api::VIEW, &format!("source/{}", l.source)),
    );
    // The error is a code (`location_denied`…) or the store's words.
    let why = |lang: Language| {
        let code = l.error.trim();
        if super::has_text(&format!("why.{code}")) {
            reason(lang, code)
        } else {
            super::clip(code, 500)
        }
    };
    b["detail"] = both_with(2000, |lang| {
        text(lang, "listing.detail", &[("why", why(lang))])
    });
    b["facts"] = json!([fact("source", &l.source)]);
    b["link"] = json!(format!("/apps/quality/sources/{}/files", l.source));
    Notice {
        key: key("files-listing", &[&l.source]),
        body: b,
        version: Some(format!("{}", l.listed_at.timestamp())),
        removable: true,
    }
}

/// A set's files whose structure changed, not accepted nor discarded yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Changed {
    pub source: String,
    pub set: String,
    pub files: i64,
    /// The newest such file's name.
    pub newest: Option<String>,
}

/// The changed files' notification; none when there are none.
pub fn changed(c: &Changed) -> Option<Notice> {
    if c.files <= 0 {
        return None;
    }
    let values = [("source", c.source.clone()), ("set", c.set.clone())];
    let mut b = body(
        State::Notice,
        both("fileChanged.title", &values, 200),
        audience(crate::source_api::MANAGE, &format!("source/{}", c.source)),
    );
    b["detail"] = both(
        "fileChanged.detail",
        &[("count", c.files.to_string())],
        2000,
    );
    let mut facts: Vec<Value> = vec![
        fact("source", &c.source),
        fact("set", &c.set),
        fact("files", c.files),
    ];
    if let Some(n) = &c.newest {
        facts.push(fact("newest", n));
    }
    b["facts"] = Value::Array(facts);
    b["link"] = json!(format!(
        "/apps/quality/sources/{}/files?tab=conjuntos",
        c.source
    ));
    Some(Notice {
        key: key("file-changed", &[&c.source, &c.set]),
        body: b,
        version: None,
        removable: true,
    })
}

/// A converted file whose control totals disagree with its header (decision
/// 0114, amendment of 2026-12-27, ruling 3): its rows were loaded, the
/// finding is told once per file and layout version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChecksFailed {
    pub source: String,
    pub set: String,
    pub part: String,
    pub file: String,
    pub sha256: String,
    pub fingerprint: String,
    /// The controls that disagree, by name.
    pub failed: Vec<String>,
}

/// The finding's notification; none when every control agrees.
pub fn checks_failed(c: &ChecksFailed) -> Option<Notice> {
    if c.failed.is_empty() {
        return None;
    }
    let values = [("source", c.source.clone()), ("file", c.file.clone())];
    let mut b = body(
        State::Notice,
        both("fileChecks.title", &values, 200),
        audience(crate::source_api::VIEW, &format!("source/{}", c.source)),
    );
    b["detail"] = both(
        "fileChecks.detail",
        &[
            ("count", c.failed.len().to_string()),
            ("names", c.failed.join(", ")),
        ],
        2000,
    );
    b["facts"] = json!([
        fact("source", &c.source),
        fact("set", format!("{}.{}", c.set, c.part)),
        fact("file", &c.file),
        fact("checks", c.failed.join(", ")),
    ]);
    b["link"] = json!(format!("/apps/quality/sources/{}/files", c.source));
    let short: String = c.sha256.chars().take(16).collect();
    Some(Notice {
        key: key("file-checks", &[&c.source, &short]),
        body: b,
        version: Some(c.fingerprint.clone()),
        removable: false,
    })
}

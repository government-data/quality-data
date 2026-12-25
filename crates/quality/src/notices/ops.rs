//! The other long operations' notifications: a source or a dataset deleted
//! in the background (`running` until its lake objects or gold rows are
//! gone, then `done`), a configuration release waiting for approval
//! (`notice` for whoever approves its rules, removed once decided) and a
//! campaign's send (`running` while its e-mails are queued, then `done`
//! with its counts).

use chrono::{DateTime, Utc};
use serde_json::{json, Value};

use super::{audience, body, both, both_with, fact, key, text, Notice, State};

/// Tries after which a source's deletion that keeps failing is told failed
/// (it is still tried again, with its backoff).
pub const SOURCE_DELETION_FAILED_AFTER: i32 = 3;

/// A files source's deletion (`quality.source_deletions`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceDeletion {
    pub id: String,
    pub source: String,
    pub objects_removed: i64,
    pub tries: i32,
    pub last_error: Option<String>,
    pub done: bool,
}

pub fn source_deletion(d: &SourceDeletion) -> Notice {
    let values = [("source", d.source.clone())];
    let failing = !d.done && d.last_error.is_some() && d.tries >= SOURCE_DELETION_FAILED_AFTER;
    let (state, title) = match (d.done, failing) {
        (true, _) => (State::Done, "sourceDeletion.done"),
        (false, true) => (State::Failed, "sourceDeletion.failed"),
        (false, false) => (State::Running, "sourceDeletion.running"),
    };
    let mut b = body(
        state,
        both(title, &values, 200),
        audience(crate::source_api::MANAGE, &format!("source/{}", d.source)),
    );
    if state == State::Running {
        b["progress"] = json!({ "stage": both("sourceDeletion.stage", &[], 100) });
    }
    if let (Some(e), false) = (&d.last_error, d.done) {
        let e = super::clip(e, 500);
        b["detail"] = both("sourceDeletion.retrying", &[("error", e)], 2000);
    }
    let mut facts = vec![
        fact("source", &d.source),
        fact("objects", d.objects_removed),
    ];
    if d.tries > 1 {
        facts.push(fact("tries", d.tries));
    }
    b["facts"] = Value::Array(facts);
    b["link"] = json!("/apps/quality/sources");
    Notice {
        key: key("source-deletion", &[&d.source, short(&d.id)]),
        body: b,
        version: d.done.then(|| format!("done:{}", d.objects_removed)),
        removable: false,
    }
}

/// A dataset's deletion (`quality.dataset_deletions`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatasetDeletion {
    pub id: String,
    pub dataset: String,
    /// `keep` (to map it again) or `all`.
    pub mode: String,
    pub gold_done: bool,
    pub restored: bool,
}

pub fn dataset_deletion(d: &DatasetDeletion) -> Notice {
    let values = [("dataset", d.dataset.clone())];
    let (state, title) = if d.restored {
        (State::Done, "datasetDeletion.restored")
    } else if d.mode == "keep" {
        (State::Done, "datasetDeletion.kept")
    } else if d.gold_done {
        (State::Done, "datasetDeletion.done")
    } else {
        (State::Running, "datasetDeletion.running")
    };
    let mut b = body(
        state,
        both(title, &values, 200),
        audience(
            crate::dataset_delete_api::MANAGE,
            &format!("dataset/{}", d.dataset),
        ),
    );
    if state == State::Running {
        b["progress"] = json!({ "stage": both("datasetDeletion.stage", &[], 100) });
    }
    if d.mode == "keep" && !d.restored {
        b["detail"] = both("datasetDeletion.keptDetail", &[], 2000);
    }
    b["facts"] = json!([fact("dataset", &d.dataset)]);
    Notice {
        key: key("dataset-deletion", &[&d.dataset, short(&d.id)]),
        body: b,
        version: (state != State::Running).then(|| title.to_owned()),
        removable: false,
    }
}

/// A configuration release waiting for approval.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    pub datasets: Vec<String>,
    pub conflicts: i64,
}

/// For whoever approves its tables' rules: approving asks it of every one,
/// so the first stands for all (anyone who may approve may on it); a
/// release of no table, for administrators.
pub fn release(r: &Release) -> Notice {
    let values = [("version", r.version.clone())];
    // Approving takes ApproveRules on every dataset of the release; the
    // core's audience names one permission, so a release of several
    // datasets (or none) is for the administrators.
    let who = match r.datasets.as_slice() {
        [d] => audience(crate::draft_api::APPROVE, &format!("catalog/{d}")),
        _ => json!("admin"),
    };
    let mut b = body(State::Notice, both("release.title", &values, 200), who);
    let mut detail = both("release.detail", &values, 2000);
    if r.conflicts > 0 {
        let more = both(
            "release.conflicts",
            &[("count", r.conflicts.to_string())],
            500,
        );
        for lang in ["es", "en"] {
            let joined = format!(
                "{}\n\n{}",
                detail[lang].as_str().unwrap_or_default(),
                more[lang].as_str().unwrap_or_default()
            );
            detail[lang] = json!(super::clip(&joined, 2000));
        }
    }
    b["detail"] = detail;
    let mut facts = vec![fact("version", &r.version)];
    if !r.datasets.is_empty() {
        facts.push(fact("datasets", r.datasets.join(", ")));
    }
    if r.conflicts > 0 {
        facts.push(fact("conflicts", r.conflicts));
    }
    b["facts"] = Value::Array(facts);
    if let Some(d) = r.datasets.first() {
        b["link"] = json!(format!("/apps/quality/rules?dataset={d}"));
    }
    Notice {
        key: key("config-release", &[&r.version]),
        body: b,
        version: None,
        removable: true,
    }
}

/// A campaign's send (`campaign_sends` and its deliveries).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CampaignSend {
    pub campaign: String,
    pub name: String,
    pub send: String,
    pub occasion: String,
    pub datasets: Vec<String>,
    pub queued: i64,
    pub sent: i64,
    pub failed: i64,
    pub not_notified: i64,
    pub queued_at: DateTime<Utc>,
}

/// The send's notification; none for a send of no e-mail.
pub fn campaign_send(s: &CampaignSend) -> Option<Notice> {
    let total = s.queued + s.sent + s.failed + s.not_notified;
    if total == 0 {
        return None;
    }
    let state = if s.queued > 0 {
        State::Running
    } else if s.sent == 0 && s.failed > 0 {
        State::Failed
    } else {
        State::Done
    };
    let title = match state {
        State::Running => "campaign.running",
        State::Failed => "campaign.failed",
        State::Done | State::Notice => "campaign.done",
    };
    let who = match s.datasets.first() {
        Some(d) => audience(crate::edit_api::EDIT, &format!("catalog/{d}")),
        None => json!("admin"),
    };
    let mut b = body(state, both(title, &[("name", s.name.clone())], 200), who);
    let done = total - s.queued;
    if state == State::Running {
        let stage = both(
            "campaign.stage",
            &[("done", done.to_string()), ("total", total.to_string())],
            100,
        );
        b["progress"] = if total <= 1000 {
            json!({ "stage": stage, "step": done.max(1), "steps": total })
        } else {
            json!({ "stage": stage })
        };
    }
    // The occasion is a code (`start`, `scheduled`, `cut`, `reminder`):
    // said in each language in the detail (a fact's value is one text).
    b["detail"] = both_with(2000, |l| {
        let occasion = text(l, &format!("campaign.occasion.{}", s.occasion), &[]);
        text(
            l,
            "campaign.detail",
            &[
                ("occasion", occasion),
                ("sent", s.sent.to_string()),
                ("failed", s.failed.to_string()),
                ("notNotified", s.not_notified.to_string()),
            ],
        )
    });
    let mut facts = vec![
        fact("campaign", &s.name),
        fact("sent", s.sent),
        fact("failed", s.failed),
        fact("notNotified", s.not_notified),
    ];
    if s.queued > 0 {
        facts.push(fact("queued", s.queued));
    }
    b["facts"] = Value::Array(facts);
    b["link"] = json!("/apps/quality/rules?campaigns=1");
    Some(Notice {
        key: key("campaign-send", &[short(&s.campaign), &s.send]),
        body: b,
        version: (state != State::Running)
            .then(|| format!("{}:{}:{}", s.sent, s.failed, s.not_notified)),
        removable: false,
    })
}

/// The first 8 characters of an id, enough within its subject.
fn short(id: &str) -> &str {
    id.get(..8).unwrap_or(id)
}

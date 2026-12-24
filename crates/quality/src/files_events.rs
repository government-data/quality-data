//! A files source's events (decision 0114, amendment of 2026-12-24): the
//! lake posts an event as soon as an object is created or removed under a
//! files source's prefix (one webhook target per lake, one rule per
//! source's prefix, set by [`crate::files_events_subs`]). The receiver
//! keeps each event ([`receive`]) and answers at once; a worker
//! ([`handle_pending`]) handles them in order:
//!
//! - created: the object's ETag, size and time read from the bucket (never
//!   from the event: only its bucket and key are taken), the file recorded
//!   as a listing would (`seen_by` = `event`) and checked against its set
//!   (its first bytes only); a new file of a set cut on arrival queues the
//!   set's datasets' cut;
//! - removed: once the bucket no longer has it, the file is gone (its
//!   loaded rows kept, as a listing records it).
//!
//! The same event delivered again (the lake delivers at least once) is the
//! same row (`bucket`, `key`, kind, sequencer and ETag). Listing stays the
//! reconciliation (once a day, "Listar ahora", and the only path for an
//! external S3). Names only in logs, never a value.

use std::sync::Arc;

use quality_files::location::{Location, LOCATION_FOLDER};
use serde_json::Value;
use sqlx::PgPool;

use crate::files_api::LakeFiles;
use crate::files_location::{Locations, Opened};

/// An event as kept: only what identifies it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub bucket: String,
    pub key: String,
    /// `created` or `removed`.
    pub kind: &'static str,
    /// The sequencer and ETag: the same event delivered again.
    pub tag: String,
}

/// The longest key taken (S3's limit).
const MAX_KEY: usize = 1024;

/// The events of a webhook's body (an S3 event: `Records`), others left
/// out. Pure.
#[must_use]
pub fn parse(body: &Value) -> Vec<Event> {
    let Some(records) = body["Records"].as_array() else {
        return Vec::new();
    };
    records.iter().filter_map(record).collect()
}

fn record(r: &Value) -> Option<Event> {
    let name = r["eventName"].as_str()?;
    let kind = if name.starts_with("s3:ObjectCreated:") {
        "created"
    } else if name.starts_with("s3:ObjectRemoved:") {
        "removed"
    } else {
        return None;
    };
    let bucket = r["s3"]["bucket"]["name"].as_str()?;
    let object = &r["s3"]["object"];
    let key = decode_key(object["key"].as_str()?)?;
    if bucket.is_empty() || bucket.len() > 63 || key.is_empty() || key.len() > MAX_KEY {
        return None;
    }
    let tag = format!(
        "{}:{}",
        object["sequencer"].as_str().unwrap_or_default(),
        object["eTag"]
            .as_str()
            .unwrap_or_default()
            .trim_matches('"')
    );
    Some(Event {
        bucket: bucket.to_string(),
        key,
        kind,
        tag: tag.chars().take(200).collect(),
    })
}

/// An event's `object.key`: form-encoded (`+` a space, `%XX` a byte).
#[must_use]
pub fn decode_key(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' => {
                let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                i += 3;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    let key = String::from_utf8(out).ok()?;
    (!key.chars().any(char::is_control)).then_some(key)
}

/// Keeps `events`; how many were new (not a delivery again).
pub async fn receive(pool: &PgPool, events: &[Event]) -> Result<usize, sqlx::Error> {
    let mut new = 0;
    for e in events {
        new += sqlx::query(
            "INSERT INTO quality.file_events (bucket, key, kind, tag) VALUES ($1, $2, $3, $4)
             ON CONFLICT DO NOTHING",
        )
        .bind(&e.bucket)
        .bind(&e.key)
        .bind(e.kind)
        .bind(&e.tag)
        .execute(pool)
        .await?
        .rows_affected();
    }
    Ok(usize::try_from(new).unwrap_or(0))
}

/// What the worker needs: the database, the sources' locations, and the
/// catalog (who maps a set, for a cut on arrival).
#[derive(Clone)]
#[allow(missing_debug_implementations)]
pub struct Worker {
    pub pool: PgPool,
    pub locations: Arc<dyn Locations>,
    pub catalog: Option<Arc<dyn crate::catalog::Catalog>>,
}

/// How many events one pass handles at most.
const BATCH: i64 = 200;

/// Handles the events not handled yet, oldest first: how many.
pub async fn handle_pending(w: &Worker) -> Result<usize, sqlx::Error> {
    let rows: Vec<(i64, String, String, String)> = sqlx::query_as(
        "SELECT id, bucket, key, kind FROM quality.file_events
          WHERE done_at IS NULL ORDER BY id LIMIT $1",
    )
    .bind(BATCH)
    .fetch_all(&w.pool)
    .await?;
    let count = rows.len();
    for (id, bucket, key, kind) in rows {
        let outcome = match handle(w, &bucket, &key, &kind).await {
            Ok(o) => o,
            Err(e) => {
                tracing::warn!(bucket, kind, "a file event not handled: {e}");
                "failed"
            }
        };
        sqlx::query("UPDATE quality.file_events SET done_at = now(), outcome = $2 WHERE id = $1")
            .bind(id)
            .bind(outcome)
            .execute(&w.pool)
            .await?;
    }
    // Handled events are kept a week (what the page's "by event" reads is
    // on the file itself).
    sqlx::query("DELETE FROM quality.file_events WHERE done_at < now() - interval '7 days'")
        .execute(&w.pool)
        .await?;
    Ok(count)
}

/// The files sources over the lake's `bucket` whose prefix holds `key`,
/// with that prefix.
async fn sources_of(
    pool: &PgPool,
    bucket: &str,
    key: &str,
) -> Result<Vec<(String, String)>, sqlx::Error> {
    let names: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM quality.sources
          WHERE driver = $1 AND fields->>'location' = 'lake' AND fields->>'bucket' = $2",
    )
    .bind(crate::source::FILES.id)
    .bind(bucket)
    .fetch_all(pool)
    .await?;
    let mut out = Vec::new();
    for name in names {
        if let Location::Lake { bucket: b, prefix } =
            crate::files_location::location_of(pool, &name).await?
        {
            if b == bucket && key.starts_with(&prefix) {
                out.push((name, prefix));
            }
        }
    }
    Ok(out)
}

async fn handle(w: &Worker, bucket: &str, key: &str, kind: &str) -> Result<&'static str, String> {
    let sources = sources_of(&w.pool, bucket, key)
        .await
        .map_err(|e| e.to_string())?;
    if sources.is_empty() {
        return Ok("no_source");
    }
    let mut outcome = "skipped";
    for (source, prefix) in sources {
        let Some(name) = quality_files::location::name_of(&prefix, key) else {
            continue;
        };
        if crate::files::listed_verdict(name).is_some() {
            continue;
        }
        let Ok(Opened::At { files, .. }) = w.locations.open(&source).await else {
            outcome = "no_source";
            continue;
        };
        let object = object(files.as_ref(), key).await?;
        outcome = match (kind, object) {
            ("created", Some(o)) => created(w, &source, name, &o, files.as_ref()).await?,
            ("created", None) => "vanished",
            (_, Some(_)) => "unchanged",
            (_, None) => removed(&w.pool, &source, name).await?,
        };
    }
    Ok(outcome)
}

/// The object at `key` as the bucket lists it now; none when not there.
async fn object(
    store: &dyn LakeFiles,
    key: &str,
) -> Result<Option<quality_files::location::Listed>, String> {
    let page = store.list_objects(key, None).await?;
    Ok(page
        .objects
        .into_iter()
        .find(|o| o.key == key)
        .map(|mut o| {
            o.modified = crate::files_location::normal_time(&o.modified);
            o
        }))
}

async fn created(
    w: &Worker,
    source: &str,
    name: &str,
    o: &quality_files::location::Listed,
    store: &dyn LakeFiles,
) -> Result<&'static str, String> {
    let new = crate::files_location::record_object(&w.pool, source, name, o, "event")
        .await
        .map_err(|e| e.to_string())?;
    if !new {
        // Gone and back as it was: current again.
        crate::files::mark_gone(&w.pool, source, LOCATION_FOLDER, &[name.to_string()], true)
            .await
            .map_err(|e| e.to_string())?;
        return Ok("unchanged");
    }
    tracing::info!(source, file = name, "a file arrived (the lake's event)");
    crate::files_sets::check_pending(&w.pool, source, store, None, 20).await?;
    crate::files_events_subs::arrived(w, source, name).await?;
    Ok("recorded")
}

async fn removed(pool: &PgPool, source: &str, name: &str) -> Result<&'static str, String> {
    let gone = crate::files::mark_gone(pool, source, LOCATION_FOLDER, &[name.to_string()], false)
        .await
        .map_err(|e| e.to_string())?;
    if gone > 0 {
        tracing::warn!(
            source,
            file = name,
            "a file is gone from its source's bucket: its loaded rows are kept"
        );
    }
    Ok("gone")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn body(name: &str, key: &str) -> Value {
        json!({ "EventName": name, "Key": format!("files/{key}"), "Records": [{
            "eventName": name,
            "s3": { "bucket": { "name": "files" },
                    "object": { "key": key, "eTag": "abc", "sequencer": "18F4" } } }] })
    }

    #[test]
    fn an_event_gives_its_bucket_key_kind_and_tag_only() {
        let e = parse(&body("s3:ObjectCreated:Put", "data%2Fventas+dic.csv"));
        assert_eq!(
            e,
            [Event {
                bucket: "files".into(),
                key: "data/ventas dic.csv".into(),
                kind: "created",
                tag: "18F4:abc".into(),
            }]
        );
        assert_eq!(
            parse(&body("s3:ObjectRemoved:Delete", "a.csv"))[0].kind,
            "removed"
        );
        assert!(parse(&body("s3:ObjectAccessed:Get", "a.csv")).is_empty());
        assert!(parse(&json!({})).is_empty());
    }

    #[test]
    fn keys_are_decoded_and_bad_ones_refused() {
        assert_eq!(decode_key("a%2Bb+c").as_deref(), Some("a+b c"));
        assert_eq!(decode_key("Bogot%C3%A1.csv").as_deref(), Some("Bogotá.csv"));
        assert_eq!(decode_key("a%2"), None);
        assert_eq!(decode_key("a%0Ab"), None);
        assert_eq!(decode_key("%FF"), None);
    }
}

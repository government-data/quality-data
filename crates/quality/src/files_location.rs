//! A files source over a bucket (decision 0114, amendment of 2026-12-22):
//! where its raw files are ([`Location`]), a reader of them, and each
//! listing of its prefix against what quality knows. The server's adapter
//! ([`Locations`]) reads a data bucket of the lake with read-only keys the
//! core gives for a claimed prefix, or an S3-compatible store with the
//! source's own access key; it never writes there.
//!
//! A listing ([`refresh`]): each object under the prefix, sub-folders
//! included (up to `MAX_DEPTH` levels), is a file by its name, its key
//! without the prefix; a name never seen, or whose object changed (ETag, size or
//! time), is recorded under its object's id ([`object_id`]: never read
//! here, its content is read when a cut converts it; other content is the
//! name's new file: a correction, as an upload with `replace`); a name no longer
//! listed is recorded as gone (its loaded rows kept, never a correction);
//! a gone name listed again as it was is back. Each listing is a row of
//! `quality.source_listings` (counts, names left out, gone names); logged
//! with names and counts only, never a value.

use std::sync::Arc;

use quality_files::location::{reconcile, Location, LOCATION_FOLDER};
use serde::Serialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use utoipa::ToSchema;

use crate::files::{self, ListedFile};
use crate::files_api::LakeFiles;
use crate::source::Source;

/// Why a location could not be read: its code (es/en texts in the UI).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum LocationFailure {
    /// The store refused the keys (wrong or without rights there).
    LocationDenied,
    /// No such bucket.
    LocationNotFound,
    /// The store did not answer.
    LocationUnreachable,
    /// Its certificate is not trusted (a CA missing or wrong).
    LocationTls,
    /// A lake bucket an administrator has not marked as a data bucket.
    NotADataBucket,
    /// The source's fields are not a location.
    LocationInvalid,
    /// Nothing here reads locations (no core).
    LocationUnavailable,
}

impl LocationFailure {
    /// Its code.
    #[must_use]
    pub fn code(self) -> &'static str {
        match self {
            Self::LocationDenied => "location_denied",
            Self::LocationNotFound => "location_not_found",
            Self::LocationUnreachable => "location_unreachable",
            Self::LocationTls => "location_tls",
            Self::NotADataBucket => "not_a_data_bucket",
            Self::LocationInvalid => "location_invalid",
            Self::LocationUnavailable => "location_unavailable",
        }
    }
}

/// A source's raw files: the landing (the module's lake objects), or a
/// location and its reader.
#[derive(Clone)]
#[allow(missing_debug_implementations)]
pub enum Opened {
    Landing,
    At {
        location: Location,
        files: Arc<dyn LakeFiles>,
    },
}

/// What a test of a location found: the objects and folders right under
/// its prefix (a first page).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, ToSchema)]
pub struct Probe {
    pub objects: usize,
    pub folders: usize,
    /// More than a page under it.
    pub more: bool,
}

/// Why a store's call failed, from its text (an HTTP status and the
/// store's code, or the client's error): what the form says.
#[must_use]
pub fn classify_text(e: &str) -> LocationFailure {
    use LocationFailure as F;
    let low = e.to_ascii_lowercase();
    if low.contains("not_a_data_bucket") {
        F::NotADataBucket
    } else if low.contains("http 403")
        || low.contains("http 401")
        || low.contains("not_claimed")
        || low.contains("invalidaccesskeyid")
        || low.contains("signaturedoesnotmatch")
        || low.contains("accessdenied")
    {
        F::LocationDenied
    } else if low.contains("http 404") || low.contains("nosuchbucket") {
        F::LocationNotFound
    } else if low.contains("certificate") || low.contains("unknownissuer") {
        F::LocationTls
    } else {
        F::LocationUnreachable
    }
}

/// The server's adapter to the places raw files are.
#[async_trait::async_trait]
pub trait Locations: Send + Sync {
    /// Where `source`'s raw files are, and a reader of them.
    async fn open(&self, source: &str) -> Result<Opened, LocationFailure>;
    /// Lists the first page of a location as `source` writes it (its
    /// secrets merged over the saved ones), changing nothing.
    async fn test(&self, source: &Source) -> Result<Probe, LocationFailure>;
    /// Claims `bucket` under `prefix` of the lake for `source` (the core
    /// refuses a bucket that is not a data bucket).
    async fn claim(&self, source: &str, bucket: &str, prefix: &str) -> Result<(), LocationFailure>;
    /// Releases `source`'s claim, if any.
    async fn release(&self, source: &str) -> Result<(), String>;
    /// The lake's data buckets, by name.
    async fn data_buckets(&self) -> Result<Vec<String>, LocationFailure>;
    /// The lake's webhook target to quality's route `path` (an internal
    /// one), sending `token`: what the lake says of it (`online`, …).
    async fn events_target(&self, path: &str, token: &str) -> Result<String, String> {
        let _ = (path, token);
        Err("the lake's file events are not served here".into())
    }
    /// Quality's rules on the lake's `bucket`: one per prefix (none: its
    /// rules taken off).
    async fn events_bucket(&self, bucket: &str, prefixes: &[String]) -> Result<(), String> {
        let _ = (bucket, prefixes);
        Err("the lake's file events are not served here".into())
    }
}

/// The files sources over a lake bucket an administrator has not marked
/// as a data bucket yet: they wait for it (a schedule's fire of their
/// datasets' cuts answers `425 waits_for_data_bucket`; the files dialog
/// says so), and are claimed again every minute until it is.
static WAITING: std::sync::Mutex<std::collections::BTreeSet<String>> =
    std::sync::Mutex::new(std::collections::BTreeSet::new());

/// Whether `source` waits for its data bucket.
#[must_use]
pub fn waiting(source: &str) -> bool {
    WAITING.lock().map(|w| w.contains(source)).unwrap_or(false)
}

fn set_waiting(source: &str, waits: bool) {
    if let Ok(mut w) = WAITING.lock() {
        if waits {
            w.insert(source.to_string());
        } else {
            w.remove(source);
        }
    }
}

/// Claims `source`'s data bucket (a source over a lake location),
/// recording whether it waits for an administrator to mark it.
pub async fn claim(
    locations: &dyn Locations,
    source: &str,
    bucket: &str,
    prefix: &str,
) -> Result<(), LocationFailure> {
    let claimed = locations.claim(source, bucket, prefix).await;
    match &claimed {
        Ok(()) => set_waiting(source, false),
        Err(LocationFailure::NotADataBucket) => set_waiting(source, true),
        Err(_) => {}
    }
    claimed
}

/// Every files source over a lake location claimed again (the server's
/// minute loop): one marked meanwhile stops waiting. Declared sources of
/// a release not saved yet are claimed too (their buckets show pending).
pub async fn claim_all(pool: &PgPool, locations: &dyn Locations) -> Result<(), sqlx::Error> {
    let names: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM quality.sources WHERE driver = $1 AND fields->>'location' = 'lake'",
    )
    .bind(crate::source::FILES.id)
    .fetch_all(pool)
    .await?;
    for name in names {
        if let Location::Lake { bucket, prefix } = location_of(pool, &name).await? {
            let before = waiting(&name);
            let after = claim(locations, &name, &bucket, &prefix).await;
            if before && after.is_ok() {
                tracing::info!(
                    source = name,
                    bucket,
                    "a files source's data bucket is marked: it is read"
                );
            }
        }
    }
    // A release's declared files sources not saved yet: their buckets
    // asked for, so an administrator sees them pending in Settings → Lake.
    for d in crate::source_store::declared(pool).await? {
        if d.driver != crate::source::FILES.id {
            continue;
        }
        if let Ok(Location::Lake { bucket, prefix }) = Location::of(&d.fields, &[]) {
            let _ = claim(locations, &d.name, &bucket, &prefix).await;
        }
    }
    Ok(())
}

/// A listing's outcome, as the files dialog shows it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, ToSchema)]
pub struct Listing {
    pub new: usize,
    pub changed: usize,
    pub gone: usize,
    pub back: usize,
    pub unchanged: usize,
    /// Objects not read, by name and why (at most 50).
    pub skipped: Vec<SkippedFile>,
    /// How many objects were not read in all (`skipped` names 50).
    pub skipped_count: usize,
    /// Folders under the prefix read (sub-folders included).
    pub folders: usize,
    /// Names gone now.
    pub gone_names: Vec<String>,
    /// Objects that vanished between the listing and their read.
    pub vanished: usize,
}

/// An object a listing does not read: its name under the prefix and why
/// (`name`: a part of it cannot be a file's or folder's name; `depth`:
/// more folders under the prefix than are read; `format`: a format files
/// sources do not read, by its extension).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize, ToSchema)]
pub struct SkippedFile {
    pub name: String,
    pub reason: String,
}

/// A listing's skipped objects as kept: listings before 2026-12-23 kept
/// names only (their reason was the name).
fn skipped_kept(v: serde_json::Value) -> Vec<SkippedFile> {
    #[derive(serde::Deserialize)]
    #[serde(untagged)]
    enum Kept {
        Named(SkippedFile),
        Old(String),
    }
    serde_json::from_value::<Vec<Kept>>(v)
        .unwrap_or_default()
        .into_iter()
        .map(|k| match k {
            Kept::Named(s) => s,
            Kept::Old(name) => SkippedFile {
                name,
                reason: "name".into(),
            },
        })
        .collect()
}

/// How many objects one listing reads at most.
pub const MAX_OBJECTS: usize = 100_000;

/// Lists `source`'s location and records what changed (one listing of a
/// source at a time). `run`: the cut's step that asked; `by`: the person.
pub async fn refresh(
    pool: &PgPool,
    source: &str,
    location: &Location,
    store: &dyn LakeFiles,
    (run, by): (Option<&str>, Option<&str>),
) -> Result<Listing, String> {
    let Some((_, prefix)) = location.bucket_prefix() else {
        return Ok(Listing::default());
    };
    let mut lock = pool.acquire().await.map_err(|e| e.to_string())?;
    sqlx::query("SELECT pg_advisory_lock(hashtext('quality.files-listing:' || $1))")
        .bind(source)
        .execute(&mut *lock)
        .await
        .map_err(|e| e.to_string())?;
    let outcome = listed(pool, source, prefix, store).await;
    let _ = sqlx::query("SELECT pg_advisory_unlock(hashtext('quality.files-listing:' || $1))")
        .bind(source)
        .execute(&mut *lock)
        .await;
    let (counts, skipped, error) = match &outcome {
        Ok(l) => (
            json!({ "new": l.new, "changed": l.changed, "gone": l.gone, "back": l.back,
                    "unchanged": l.unchanged, "folders": l.folders, "vanished": l.vanished,
                    "gone_names": l.gone_names, "skipped": l.skipped_count }),
            json!(l.skipped),
            None,
        ),
        Err(e) => (json!({}), json!([]), Some(e.clone())),
    };
    sqlx::query(
        "INSERT INTO quality.source_listings (source, run, listed_by, counts, skipped, error)
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(source)
    .bind(run)
    .bind(by)
    .bind(counts)
    .bind(skipped)
    .bind(error)
    .execute(pool)
    .await
    .map_err(|e| e.to_string())?;
    match &outcome {
        Ok(l) => {
            for name in &l.gone_names {
                tracing::warn!(
                    source,
                    file = name,
                    "a file is gone from its source's bucket: its loaded rows are kept"
                );
            }
            tracing::info!(
                source,
                run,
                new = l.new,
                changed = l.changed,
                gone = l.gone,
                back = l.back,
                unchanged = l.unchanged,
                skipped = l.skipped_count,
                folders = l.folders,
                "a files source's bucket listed"
            );
        }
        Err(e) => tracing::warn!(source, run, "a files source's bucket not listed: {e}"),
    }
    outcome
}

/// Every object under `prefix`, folder by folder (breadth first) to
/// `MAX_DEPTH` levels: the objects, how many folders were read, and the
/// folders too deep to read (named, their objects not listed).
async fn walk(
    prefix: &str,
    store: &dyn LakeFiles,
) -> Result<(Vec<quality_files::location::Listed>, usize, Vec<String>), String> {
    let mut objects = Vec::new();
    let mut folders = 0;
    let mut deep: Vec<String> = Vec::new();
    let mut queue = std::collections::VecDeque::from([(prefix.to_string(), 0usize)]);
    while let Some((at, depth)) = queue.pop_front() {
        let mut after: Option<String> = None;
        loop {
            let page = store.list_objects(&at, after.as_deref()).await?;
            for f in page.folders {
                if depth < quality_files::location::MAX_DEPTH {
                    folders += 1;
                    queue.push_back((f, depth + 1));
                } else {
                    deep.push(f);
                }
            }
            objects.extend(page.objects.into_iter().map(|mut o| {
                o.modified = normal_time(&o.modified);
                o
            }));
            if objects.len() > MAX_OBJECTS {
                return Err(format!("more than {MAX_OBJECTS} objects under the prefix"));
            }
            match page.next {
                Some(n) => after = Some(n),
                None => break,
            }
        }
    }
    Ok((objects, folders, deep))
}

async fn listed(
    pool: &PgPool,
    source: &str,
    prefix: &str,
    store: &dyn LakeFiles,
) -> Result<Listing, String> {
    let (objects, folders, deep) = walk(prefix, store).await?;
    let known = files::known_listed(pool, source, LOCATION_FOLDER)
        .await
        .map_err(|e| e.to_string())?;
    let mut changes = reconcile(prefix, &known, &objects, files::listed_verdict);
    // A folder too deep is named once, its objects not listed.
    changes
        .skipped
        .extend(deep.iter().filter_map(|f| f.strip_prefix(prefix)).map(|f| {
            quality_files::location::Skipped {
                name: f.to_string(),
                reason: quality_files::location::Skip::Depth,
            }
        }));
    // A gone file put back with its content but a new object (another
    // ETag or time) is back, not changed.
    let was_gone: std::collections::BTreeSet<&str> = known
        .iter()
        .filter(|k| k.gone)
        .map(|k| k.name.as_str())
        .collect();
    let mut out = Listing {
        unchanged: changes.unchanged,
        folders,
        skipped_count: changes.skipped.len(),
        skipped: changes
            .skipped
            .iter()
            .take(50)
            .map(|s| SkippedFile {
                name: s.name.clone(),
                reason: s.reason.code().into(),
            })
            .collect(),
        ..Listing::default()
    };
    for (o, changed) in changes
        .new
        .iter()
        .map(|o| (o, false))
        .chain(changes.changed.iter().map(|o| (o, true)))
    {
        let Some(name) = quality_files::location::name_of(prefix, &o.key) else {
            continue;
        };
        let new = record_object(pool, source, name, o, "listing")
            .await
            .map_err(|e| e.to_string())?;
        match (new, changed) {
            (true, false) => out.new += 1,
            (true, true) => out.changed += 1,
            (false, _) if was_gone.contains(name) => out.back += 1,
            (false, _) => out.unchanged += 1,
        }
    }
    out.gone = usize::try_from(
        files::mark_gone(pool, source, LOCATION_FOLDER, &changes.gone, false)
            .await
            .map_err(|e| e.to_string())?,
    )
    .unwrap_or(0);
    out.gone_names = changes.gone;
    out.back += usize::try_from(
        files::mark_gone(pool, source, LOCATION_FOLDER, &changes.back, true)
            .await
            .map_err(|e| e.to_string())?,
    )
    .unwrap_or(0);
    Ok(out)
}

/// A store's time as compared with what was recorded (RFC 3339 in UTC,
/// milliseconds); a time that is not one as it came.
#[must_use]
pub fn normal_time(raw: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(raw)
        .map(|t| files::listed_time(t.with_timezone(&chrono::Utc)))
        .unwrap_or_else(|_| raw.to_string())
}

/// A bucket's object as a file's content id: what quality knows of it
/// without reading it, its ETag and size (a new object of the name, other
/// content). Kept where an upload keeps its SHA-256 (the same form), so
/// conversions, checks and loads key it alike; the content itself is read
/// only when the file is converted.
#[must_use]
pub fn object_id(etag: &str, size: u64, modified: &str) -> String {
    let tag = etag.trim_matches('"');
    let seed = if tag.is_empty() {
        format!("object:{size}:{modified}")
    } else {
        format!("object:{tag}:{size}")
    };
    format!("{:x}", Sha256::digest(seed.as_bytes()))
}

/// Records one object of a source's bucket as the file `name` (`seen_by`:
/// `event` or `listing`): `true` when it is the name's new file.
pub async fn record_object(
    pool: &PgPool,
    source: &str,
    name: &str,
    o: &quality_files::location::Listed,
    seen_by: &str,
) -> Result<bool, sqlx::Error> {
    let modified = chrono::DateTime::parse_from_rfc3339(&o.modified)
        .ok()
        .map(|t| t.with_timezone(&chrono::Utc));
    let id = object_id(&o.etag, o.size, &normal_time(&o.modified));
    let f = ListedFile {
        source,
        folder: LOCATION_FOLDER,
        name,
        key: &o.key,
        sha256: &id,
        size: o.size,
        etag: &o.etag,
        modified,
        seen_by,
    };
    files::record_listed(pool, &f).await
}

/// The newest listing of `source`, if it had one.
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct LastListing {
    #[schema(value_type = String, format = DateTime)]
    pub listed_at: chrono::DateTime<chrono::Utc>,
    pub run: Option<String>,
    #[schema(value_type = Object)]
    pub counts: serde_json::Value,
    pub skipped: Vec<SkippedFile>,
    pub error: Option<String>,
}

/// `source`'s newest listing.
pub async fn last_listing(pool: &PgPool, source: &str) -> Result<Option<LastListing>, sqlx::Error> {
    type Row = (
        chrono::DateTime<chrono::Utc>,
        Option<String>,
        serde_json::Value,
        serde_json::Value,
        Option<String>,
    );
    let row: Option<Row> = sqlx::query_as(
        "SELECT listed_at, run, counts, skipped, error FROM quality.source_listings
          WHERE source = $1 ORDER BY listed_at DESC LIMIT 1",
    )
    .bind(source)
    .fetch_optional(pool)
    .await?;
    Ok(
        row.map(|(listed_at, run, counts, skipped, error)| LastListing {
            listed_at,
            run,
            counts,
            skipped: skipped_kept(skipped),
            error,
        }),
    )
}

/// Where `source`'s fields say its files are; a source that is not one
/// (or unreadable fields) is the landing.
pub async fn location_of(pool: &PgPool, source: &str) -> Result<Location, sqlx::Error> {
    let row: Option<(
        String,
        sqlx::types::Json<std::collections::BTreeMap<String, String>>,
    )> = sqlx::query_as("SELECT driver, fields FROM quality.sources WHERE name = $1")
        .bind(source)
        .fetch_optional(pool)
        .await?;
    Ok(match row {
        Some((driver, fields)) if driver == crate::source::FILES.id => {
            // The secrets' presence is the store's concern: read here
            // without them, an S3 location is still one.
            Location::of(
                &fields.0,
                &[
                    quality_files::location::ACCESS_KEY,
                    quality_files::location::SECRET_KEY,
                ],
            )
            .or_else(|_| Location::of(&fields.0, &[]))
            .unwrap_or(Location::Landing)
        }
        _ => Location::Landing,
    })
}

/// The store `source`'s raw files are read from: its location's, or the
/// module's lake objects for the landing.
pub async fn raw_store(
    locations: Option<&Arc<dyn Locations>>,
    lake: Option<&Arc<dyn LakeFiles>>,
    pool: &PgPool,
    source: &str,
) -> Result<Option<Arc<dyn LakeFiles>>, LocationFailure> {
    let landing = || Ok(lake.cloned());
    if matches!(
        location_of(pool, source).await,
        Ok(Location::Landing) | Err(_)
    ) {
        return landing();
    }
    let Some(locations) = locations else {
        return Err(LocationFailure::LocationUnavailable);
    };
    match locations.open(source).await? {
        Opened::Landing => landing(),
        Opened::At { files, .. } => Ok(Some(files)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skipped_objects_kept_before_carry_the_name_reason() {
        let old = skipped_kept(json!(["bad'name.csv"]));
        assert_eq!(
            old,
            [SkippedFile {
                name: "bad'name.csv".into(),
                reason: "name".into()
            }]
        );
        let new = skipped_kept(json!([{ "name": "m.parquet", "reason": "format" }]));
        assert_eq!(new[0].reason, "format");
        assert!(skipped_kept(json!({})).is_empty());
    }

    #[test]
    fn times_are_compared_in_one_form() {
        assert_eq!(
            normal_time("2026-12-22T10:00:00Z"),
            "2026-12-22T10:00:00.000Z"
        );
        assert_eq!(
            normal_time("2026-12-22T05:00:00.5-05:00"),
            "2026-12-22T10:00:00.500Z"
        );
        assert_eq!(normal_time("not a time"), "not a time");
    }

    #[test]
    fn every_failure_has_a_code() {
        for f in [
            LocationFailure::LocationDenied,
            LocationFailure::LocationNotFound,
            LocationFailure::LocationUnreachable,
            LocationFailure::LocationTls,
            LocationFailure::NotADataBucket,
            LocationFailure::LocationInvalid,
            LocationFailure::LocationUnavailable,
        ] {
            let json = serde_json::to_value(f).unwrap();
            assert_eq!(json, f.code());
        }
    }
}

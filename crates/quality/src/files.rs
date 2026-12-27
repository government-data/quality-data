//! Files landed in the lake (decision 0114, points 3 and 4): where a file
//! source's objects go, what a landed file's name may be, and the rows
//! `quality.source_files` keeps of each arrival. Names and keys are pure;
//! the store functions are the shell.
//!
//! The landing is the module's own prefix of the warehouse,
//! [`LANDING`]`/<source>/<folder>/` (the core gives a module its own
//! objects only, so the decision's `landing/` is `quality/landing/`):
//!
//! | Object | Key |
//! |---|---|
//! | a file as received | `raw/<yyyy>/<mm>/<sha256>/<name>` (write-once by content) |
//! | a part converted | `conv/<series>/<part>/<sha256>-<layout>-<name>.parquet` (`<name>`: 12 hex of the file's name) |
//! | its rejects | `rejects/<series>/<part>/<sha256>-<layout>-<name>.parquet` |
//! | the source's Hive metastore | `<source>/_hive/` |

use chrono::{DateTime, Datelike, Utc};
use serde::Serialize;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use utoipa::ToSchema;

/// The module's prefix of the warehouse that files land under.
pub const LANDING: &str = "quality/landing";

/// What [`crate::source_kind::Files`] names as its catalog's location: the
/// landing, under which the `catalog` job keeps each source's metastore.
pub const METASTORE: &str = LANDING;

/// The largest file landed (ruling 9): 2 GiB.
pub const MAX_FILE: u64 = 2 << 30;

/// The longest file name, in characters.
const MAX_NAME: usize = 200;

/// The longest file name, in UTF-8 bytes: an object key's part, well under
/// S3's 1024 with the landing's prefix.
const MAX_NAME_BYTES: usize = 400;

/// The suffix of a part's rejects' table in its source's catalog.
pub const REJECTS_TABLE: &str = "__rejects";

/// The permission to land files on a source (decision 0114, point 4).
pub const LAND: &str = "quality:LandFiles";

/// A landed file's name as kept: `raw` in Unicode NFC, when it may be
/// one. Letters and digits of any script (accents, `ñ`), spaces and
/// `. _ - ( )`; 1 to 200 characters (400 bytes); never a leading or
/// trailing space, a leading dot, nor `..` (so never `.` nor `..`); never
/// `/`, `\`, a control character or any other sign. Such a name is safe
/// as an object key's last part (percent-encoded when signed), as Trino's
/// `_file` value and in SQL text (no quote), in the audit's resource and,
/// percent-encoded, in a URL's path.
#[must_use]
pub fn file_name(raw: &str) -> Option<String> {
    use unicode_normalization::UnicodeNormalization;
    let name: String = raw.nfc().collect();
    let allowed = |c: char| c.is_alphanumeric() || matches!(c, ' ' | '.' | '_' | '-' | '(' | ')');
    let ok = (1..=MAX_NAME).contains(&name.chars().count())
        && name.len() <= MAX_NAME_BYTES
        && name.chars().all(allowed)
        && !name.starts_with(['.', ' '])
        && !name.ends_with(' ')
        && !name.contains("..");
    ok.then_some(name)
}

/// Whether `name` is a landed file's name as kept ([`file_name`] gives it
/// back unchanged: valid and already in NFC).
#[must_use]
pub fn valid_file_name(name: &str) -> bool {
    file_name(name).as_deref() == Some(name)
}

/// A file's name as a location lists it, when it may be one: its key
/// under the source's prefix, each `/`-separated part a [`file_name`]
/// (kept in NFC), at most [`quality_files::location::MAX_DEPTH`] folders.
/// A landed file's name has no folder; a listed one may.
#[must_use]
pub fn listed_name(raw: &str) -> Option<String> {
    let parts: Option<Vec<String>> = raw.split('/').map(file_name).collect();
    let name = parts?.join("/");
    let ok = quality_files::location::verdict(&name, valid_file_name)
        .is_none_or(|s| s == quality_files::location::Skip::Format);
    ok.then_some(name)
}

/// Whether a listed object's name (its key under the prefix) is read as a
/// file, else why not.
#[must_use]
pub fn listed_verdict(name: &str) -> Option<quality_files::location::Skip> {
    quality_files::location::verdict(name, valid_file_name)
}

/// Whether `name` may be a folder, series or part: as a source's name, 1
/// to 63 of `a-z 0-9 _` starting with a letter (they are Trino's schemas
/// and tables).
#[must_use]
pub fn valid_folder(name: &str) -> bool {
    crate::source::valid_name(name)
}

/// The key a file lands at: by its arrival's month and its content, so a
/// replaced file never overwrites the one before it.
#[must_use]
pub fn raw_key(source: &str, folder: &str, name: &str, sha256: &str, at: DateTime<Utc>) -> String {
    format!(
        "{LANDING}/{source}/{folder}/raw/{:04}/{:02}/{sha256}/{name}",
        at.year(),
        at.month()
    )
}

/// A part's converted Parquet's folder: its Hive table's location.
#[must_use]
pub fn part_prefix(source: &str, folder: &str, series: &str, part: &str) -> String {
    format!("{LANDING}/{source}/{folder}/conv/{series}/{part}/")
}

/// A part's rejects' folder: its rejects' Hive table's location.
#[must_use]
pub fn rejects_prefix(source: &str, folder: &str, series: &str, part: &str) -> String {
    format!("{LANDING}/{source}/{folder}/rejects/{series}/{part}/")
}

/// The object a file's conversion under a layout is written to, once by
/// content, layout and name: its rows' `_file` names the file, so content
/// another name holds too is converted again under this one.
#[must_use]
pub fn conv_key(prefix: &str, sha256: &str, layout: &str, name: &str) -> String {
    let name = &format!("{:x}", Sha256::digest(name.as_bytes()))[..12];
    format!("{prefix}{sha256}-{layout}-{name}.parquet")
}

/// A source's Hive metastore folder, under the warehouse.
#[must_use]
pub fn metastore_of(source: &str) -> String {
    format!("{METASTORE}/{source}/_hive")
}

/// A layout's fingerprint: what it reads (format, encoding, header,
/// columns and types), not who confirmed it; 12 hex characters.
#[must_use]
pub fn layout_fingerprint(layout: &quality_files::Layout) -> String {
    let (sep, quote) = layout.delimiters();
    let mut text = format!(
        "{:?}\n{:?}\n{:?}\n{:?}\n[{}]",
        sep,
        quote,
        layout.encoding.value,
        layout.header.value,
        layout
            .columns
            .iter()
            .map(quality_files::Column::fingerprint_text)
            .collect::<Vec<_>>()
            .join(", ")
    );
    // A sheet's place, after a text file's items (whose fingerprints stay).
    if let quality_files::Format::Sheet {
        sheet, first_row, ..
    } = &layout.format
    {
        text.push_str(&format!("\n{:?}\n{}", sheet.value, first_row.value));
    }
    // What the amendment of 2026-12-27 added, only when used.
    text.push_str(&layout.fingerprint_extra());
    format!("{:x}", Sha256::digest(text.as_bytes()))[..12].to_string()
}

/// Whether `sha256` is a lower-case hex SHA-256.
#[must_use]
pub fn is_sha256(sha256: &str) -> bool {
    sha256.len() == 64
        && sha256
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// One arrival, as the explorer lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct LandedFile {
    pub folder: String,
    pub name: String,
    pub sha256: String,
    pub size: i64,
    /// `current`, `replaced` by a later arrival of the same name, or
    /// `gone` from its source's bucket (its loaded rows kept).
    pub state: String,
    /// `landed` through the platform, or `listed` from the source's bucket.
    pub origin: String,
    /// When it was found gone from the bucket.
    #[schema(value_type = Option<String>, format = DateTime)]
    pub gone_at: Option<DateTime<Utc>>,
    #[schema(value_type = String, format = DateTime)]
    pub landed_at: DateTime<Utc>,
    /// The account (a service account's owner).
    pub landed_by: String,
    /// That account's e-mail, as the platform's accounts say (none when
    /// they could not be read or it is gone).
    pub landed_by_email: Option<String>,
    /// The service account whose token landed it, if one did.
    pub service_account: Option<String>,
}

/// The platform's accounts' e-mails by id, for lists that name who did
/// something (the server's adapter reads the core's `/v1/accounts`).
#[async_trait::async_trait]
pub trait AccountNames: Send + Sync {
    async fn emails(&self) -> Result<std::collections::BTreeMap<String, String>, String>;
}

/// The e-mails by id `names` gives, none when it has none or fails (a
/// list still answers, with ids only).
pub async fn emails(
    names: Option<&dyn AccountNames>,
) -> std::collections::BTreeMap<String, String> {
    let Some(names) = names else {
        return Default::default();
    };
    names.emails().await.unwrap_or_else(|e| {
        tracing::warn!("files: the accounts' e-mails: {e}");
        Default::default()
    })
}

/// What an arrival of `name` is to the file there before it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Arrival {
    /// No file of that name: a new one.
    New,
    /// The same content: nothing to do.
    Same,
    /// Other content under the name: refused unless replaced (ruling 4).
    Other,
}

/// What an arrival of content `sha256` is, beside `current` (the file of
/// that name there now, by its content). Pure.
#[must_use]
pub fn arrival(current: Option<&str>, sha256: &str) -> Arrival {
    match current {
        None => Arrival::New,
        Some(c) if c == sha256 => Arrival::Same,
        Some(_) => Arrival::Other,
    }
}

/// The content of the file `name` landed in `folder` of `source` now.
pub async fn current(
    pool: &PgPool,
    source: &str,
    folder: &str,
    name: &str,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT sha256 FROM quality.source_files
          WHERE source = $1 AND folder = $2 AND name = $3 AND state = 'current'",
    )
    .bind(source)
    .bind(folder)
    .bind(name)
    .fetch_optional(pool)
    .await
}

/// An arrival to record.
#[derive(Debug, Clone)]
pub struct Landed<'a> {
    pub source: &'a str,
    pub folder: &'a str,
    pub name: &'a str,
    pub sha256: &'a str,
    pub size: u64,
    pub key: &'a str,
    pub landed_by: &'a str,
    pub service_account: Option<&'a str>,
    pub landed_at: DateTime<Utc>,
}

/// Records an arrival as the file of its name now; the one before it, if
/// any, as replaced. Content the name had before, landed again, takes a
/// new place in the landed order (`seq`): the file of a name is the one
/// landed last.
pub async fn record(pool: &PgPool, l: &Landed<'_>) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query(
        "UPDATE quality.source_files SET state = 'replaced'
          WHERE source = $1 AND folder = $2 AND name = $3 AND state = 'current'",
    )
    .bind(l.source)
    .bind(l.folder)
    .bind(l.name)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO quality.source_files
            (source, folder, name, sha256, size, key, landed_by, service_account, landed_at,
             seen_by)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, 'landing')
         ON CONFLICT (source, folder, name, sha256) DO UPDATE
            SET state = 'current', seq = DEFAULT, key = EXCLUDED.key, landed_by = EXCLUDED.landed_by,
                service_account = EXCLUDED.service_account, landed_at = EXCLUDED.landed_at,
                seen_by = 'landing'",
    )
    .bind(l.source)
    .bind(l.folder)
    .bind(l.name)
    .bind(l.sha256)
    .bind(i64::try_from(l.size).unwrap_or(i64::MAX))
    .bind(l.key)
    .bind(l.landed_by)
    .bind(l.service_account)
    .bind(l.landed_at)
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

/// The files landed on `source`, newest first.
pub async fn list(pool: &PgPool, source: &str) -> Result<Vec<LandedFile>, sqlx::Error> {
    type Row = (
        String,
        String,
        String,
        i64,
        String,
        DateTime<Utc>,
        String,
        Option<String>,
        String,
        Option<DateTime<Utc>>,
    );
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT folder, name, sha256, size, state, landed_at, landed_by, service_account,
                origin, gone_at
           FROM quality.source_files WHERE source = $1
          ORDER BY landed_at DESC, name LIMIT 5000",
    )
    .bind(source)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(
                folder,
                name,
                sha256,
                size,
                state,
                landed_at,
                landed_by,
                service_account,
                origin,
                gone_at,
            )| LandedFile {
                folder,
                name,
                sha256,
                size,
                state,
                origin,
                gone_at,
                landed_at,
                landed_by,
                landed_by_email: None,
                service_account,
            },
        )
        .collect())
}

/// The key a landed file of `source` is at, by its content.
pub async fn key_of(
    pool: &PgPool,
    source: &str,
    folder: &str,
    name: &str,
    sha256: &str,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT key FROM quality.source_files
          WHERE source = $1 AND folder = $2 AND name = $3 AND sha256 = $4",
    )
    .bind(source)
    .bind(folder)
    .bind(name)
    .bind(sha256)
    .fetch_optional(pool)
    .await
}

/// A file of a source's bucket as quality last listed it (decision 0114,
/// amendment of 2026-12-22): each name's newest row, current or gone.
pub async fn known_listed(
    pool: &PgPool,
    source: &str,
    folder: &str,
) -> Result<Vec<quality_files::location::Known>, sqlx::Error> {
    type Row = (String, i64, Option<String>, Option<DateTime<Utc>>, String);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT DISTINCT ON (name) name, size, etag, modified_at, state
           FROM quality.source_files
          WHERE source = $1 AND folder = $2 AND state IN ('current', 'gone')
          ORDER BY name, seq DESC",
    )
    .bind(source)
    .bind(folder)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(name, size, etag, modified, state)| quality_files::location::Known {
                name,
                size: u64::try_from(size).unwrap_or(0),
                etag: etag.unwrap_or_default(),
                modified: modified.map(listed_time).unwrap_or_default(),
                gone: state == "gone",
            },
        )
        .collect())
}

/// A listed object's time as compared: RFC 3339 in UTC, milliseconds.
#[must_use]
pub fn listed_time(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// A file read from its source's bucket.
#[derive(Debug, Clone)]
pub struct ListedFile<'a> {
    pub source: &'a str,
    pub folder: &'a str,
    pub name: &'a str,
    /// The object's key in its bucket.
    pub key: &'a str,
    pub sha256: &'a str,
    pub size: u64,
    pub etag: &'a str,
    pub modified: Option<DateTime<Utc>>,
    /// How quality learnt of it: `event` or `listing`.
    pub seen_by: &'a str,
}

/// Records a file read from its source's bucket: the same content as the
/// name's file now only updates what the object is (ETag, size, time);
/// other content is the name's new file, the one before it replaced (a
/// correction for the next cut, as an upload with `replace`). `true` when
/// it is a new file.
pub async fn record_listed(pool: &PgPool, f: &ListedFile<'_>) -> Result<bool, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let size = i64::try_from(f.size).unwrap_or(i64::MAX);
    let same: Option<uuid::Uuid> = sqlx::query_scalar(
        "SELECT id FROM quality.source_files
          WHERE source = $1 AND folder = $2 AND name = $3 AND sha256 = $4
            AND state IN ('current', 'gone')",
    )
    .bind(f.source)
    .bind(f.folder)
    .bind(f.name)
    .bind(f.sha256)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(id) = same {
        sqlx::query(
            "UPDATE quality.source_files
                SET state = 'current', gone_at = NULL, key = $2, size = $3, etag = $4,
                    modified_at = $5
              WHERE id = $1",
        )
        .bind(id)
        .bind(f.key)
        .bind(size)
        .bind(f.etag)
        .bind(f.modified)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        return Ok(false);
    }
    sqlx::query(
        "UPDATE quality.source_files SET state = 'replaced'
          WHERE source = $1 AND folder = $2 AND name = $3 AND state IN ('current', 'gone')",
    )
    .bind(f.source)
    .bind(f.folder)
    .bind(f.name)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO quality.source_files
            (source, folder, name, sha256, size, key, landed_by, origin, etag, modified_at,
             seen_by)
         VALUES ($1, $2, $3, $4, $5, $6, 'listing', 'listed', $7, $8, $9)
         ON CONFLICT (source, folder, name, sha256) DO UPDATE
            SET state = 'current', seq = DEFAULT, key = EXCLUDED.key, size = EXCLUDED.size,
                landed_at = now(), origin = 'listed', etag = EXCLUDED.etag,
                modified_at = EXCLUDED.modified_at, gone_at = NULL,
                seen_by = EXCLUDED.seen_by",
    )
    .bind(f.source)
    .bind(f.folder)
    .bind(f.name)
    .bind(f.sha256)
    .bind(size)
    .bind(f.key)
    .bind(f.etag)
    .bind(f.modified)
    .bind(f.seen_by)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(true)
}

/// The files of `names` gone from the source's bucket (or back in it as
/// they were, `back`): their newest row's state; nothing else changes.
pub async fn mark_gone(
    pool: &PgPool,
    source: &str,
    folder: &str,
    names: &[String],
    back: bool,
) -> Result<u64, sqlx::Error> {
    if names.is_empty() {
        return Ok(0);
    }
    let sql = if back {
        "UPDATE quality.source_files SET state = 'current', gone_at = NULL
          WHERE source = $1 AND folder = $2 AND name = ANY($3) AND state = 'gone'"
    } else {
        "UPDATE quality.source_files SET state = 'gone', gone_at = now()
          WHERE source = $1 AND folder = $2 AND name = ANY($3) AND state = 'current'"
    };
    let done = sqlx::query(sql)
        .bind(source)
        .bind(folder)
        .bind(names)
        .execute(pool)
        .await?;
    Ok(done.rows_affected())
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn a_listed_name_may_name_its_folders() {
        assert_eq!(
            listed_name("serie/ventas_2026-12-01.csv").as_deref(),
            Some("serie/ventas_2026-12-01.csv")
        );
        assert_eq!(
            listed_name("Bogota\u{301}/a.csv").as_deref(),
            Some("Bogotá/a.csv")
        );
        assert_eq!(listed_name("a.csv").as_deref(), Some("a.csv"));
        for bad in [
            "../a.csv",
            "a//b.csv",
            "/a.csv",
            "a/",
            "a/.b",
            "1/2/3/4/5/6/x.csv",
            "a/b'c.csv",
        ] {
            assert_eq!(listed_name(bad), None, "{bad}");
        }
        assert_eq!(
            listed_verdict("a/m.parquet"),
            Some(quality_files::location::Skip::Format)
        );
        assert_eq!(listed_verdict("a/m.csv"), None);
    }

    #[test]
    fn a_file_name_is_a_real_world_one_and_never_climbs_out() {
        for ok in [
            "ventas_2026-12-20.csv",
            "a",
            "A-b_c.TXT",
            "x.y.z",
            "Reporte Clientes (1).csv",
            "Año 2026 - ñandú.csv",
            "Información Bogotá.txt",
            "数据.csv",
        ] {
            assert!(valid_file_name(ok), "{ok}");
        }
        for bad in [
            "",
            ".",
            "..",
            ".hidden",
            "a/b",
            "a\\b",
            " a.csv",
            "a.csv ",
            "a..csv",
            "a\tb",
            "a\nb",
            "a\u{7f}b",
            "a'b.csv",
            "a%2Fb",
            "a;b",
            "a:b",
            "a?b",
            "a#b",
            "a*b",
            &"x".repeat(201),
            &"ñ".repeat(201),
        ] {
            assert!(!valid_file_name(bad), "{bad:?}");
            assert_eq!(file_name(bad), None, "{bad:?}");
        }
        // 200 characters of two bytes each fit; the bytes' cap is 400.
        assert!(valid_file_name(&"ñ".repeat(200)));
        assert!(!valid_file_name(&"数".repeat(200)));
    }

    #[test]
    fn a_name_is_kept_in_nfc() {
        let decomposed = "Bogota\u{301}.csv";
        assert!(!valid_file_name(decomposed));
        assert_eq!(file_name(decomposed).as_deref(), Some("Bogotá.csv"));
        assert!(valid_file_name("Bogotá.csv"));
    }

    #[test]
    fn keys_are_under_the_landing_by_month_content_and_layout() {
        let at = DateTime::parse_from_rfc3339("2026-12-20T10:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let sha = "a".repeat(64);
        assert_eq!(
            raw_key("ventas", "diario", "v.csv", &sha, at),
            format!("quality/landing/ventas/diario/raw/2026/12/{sha}/v.csv")
        );
        let p = part_prefix("ventas", "diario", "movs", "movs");
        assert_eq!(p, "quality/landing/ventas/diario/conv/movs/movs/");
        let key = conv_key(&p, &sha, "0123456789ab", "v.csv");
        assert!(key.starts_with(&format!("{p}{sha}-0123456789ab-")) && key.ends_with(".parquet"));
        assert_ne!(key, conv_key(&p, &sha, "0123456789ab", "w.csv"));
        assert_eq!(metastore_of("ventas"), "quality/landing/ventas/_hive");
        assert!(is_sha256(&sha) && !is_sha256(&"A".repeat(64)) && !is_sha256("ab"));
    }

    #[test]
    fn an_arrival_is_new_the_same_or_other_content() {
        assert_eq!(arrival(None, "a"), Arrival::New);
        assert_eq!(arrival(Some("a"), "a"), Arrival::Same);
        assert_eq!(arrival(Some("a"), "b"), Arrival::Other);
    }

    proptest! {
        #[test]
        fn a_valid_name_has_no_separator_nor_climb(n in "[A-Za-z0-9._/ \\\\()ñá:'%-]{0,12}") {
            if let Some(kept) = file_name(&n) {
                prop_assert!(!kept.contains('/') && !kept.contains('\\') && !kept.contains(".."));
                prop_assert!(kept != "." && kept.trim() == kept && !kept.starts_with('.'));
                prop_assert!(!kept.contains(['\'', '%', ':']));
                prop_assert!(valid_file_name(&kept));
            }
        }

        /// Whatever it is written with, a kept name is NFC and kept again
        /// unchanged; its object key is under its folder's `raw/`, one part.
        #[test]
        fn a_kept_name_is_stable_and_one_key_part(n in "\\PC{1,30}") {
            if let Some(kept) = file_name(&n) {
                prop_assert_eq!(file_name(&kept), Some(kept.clone()));
                let at = DateTime::parse_from_rfc3339("2026-12-20T10:00:00Z").unwrap().with_timezone(&Utc);
                let key = raw_key("s", "f", &kept, &"a".repeat(64), at);
                prop_assert_eq!(key.rsplit_once('/').map(|(_, n)| n), Some(kept.as_str()));
                prop_assert!(key.split('/').all(|p| p != ".." && p != "."));
            }
        }
    }
}

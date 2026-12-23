//! Where a files source's raw files are (decision 0114, amendment of
//! 2026-12-22): a location is a bucket and a prefix, in one of three
//! places. Pure: the fields a source writes in, a location or why not out;
//! a listing of the location against the files known, what changed.
//!
//! | `location` | Raw files | Written by | Read with |
//! |---|---|---|---|
//! | `landing` (left out) | quality's landing in the warehouse | the platform's upload | quality's own lake keys |
//! | `lake` | a data bucket of the platform's lake, under `prefix` | whoever puts them there (never quality) | read-only keys under the claimed prefix |
//! | `s3` | a bucket of an S3-compatible store at `endpoint`, under `prefix` | whoever puts them there (never quality) | the source's access key |
//!
//! Raw files are read in place, never written nor deleted out of the
//! landing; quality writes its conversions, rejects and tables in its own
//! area of the warehouse only. A location lists every object under its
//! prefix, sub-folders included up to [`MAX_DEPTH`] levels: a file's name
//! is its key without the prefix (`serie/ventas_2026-12-01.csv`), so a
//! series' name pattern names its folder. An object a listing does not
//! read is named with why ([`Skip`]).

use std::collections::BTreeMap;

/// The fields of a files source that say where its files are.
pub const LOCATION: &str = "location";
pub const BUCKET: &str = "bucket";
pub const PREFIX: &str = "prefix";
pub const ENDPOINT: &str = "endpoint";
pub const REGION: &str = "region";
pub const CA: &str = "ca";
pub const ACCESS_KEY: &str = "access_key";
pub const SECRET_KEY: &str = "secret_key";

/// The folder a location source's files are under in quality's records
/// (its layouts, its explorer's level): one, as the location is one prefix.
pub const LOCATION_FOLDER: &str = "files";

/// The longest prefix (bytes).
pub const MAX_PREFIX: usize = 512;

/// The largest CA certificate a source carries (bytes).
pub const MAX_CA: usize = 16 * 1024;

/// Where a files source's raw files are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Location {
    /// Quality's landing: uploads through the platform.
    Landing,
    /// A data bucket of the platform's lake.
    Lake { bucket: String, prefix: String },
    /// A bucket of an S3-compatible store.
    S3 {
        endpoint: String,
        region: String,
        bucket: String,
        prefix: String,
        /// A CA the store's certificate is checked against, beside the
        /// system's (PEM).
        ca: Option<String>,
    },
}

/// Why a source's fields are not a location: the field it is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocationError {
    /// Not `landing`, `lake` nor `s3`.
    Kind,
    /// A field the location needs is missing.
    Missing(&'static str),
    /// A field the location does not take.
    NotTaken(&'static str),
    /// Not a bucket's name, or one of the platform's own.
    Bucket,
    Prefix,
    Endpoint,
    Region,
    Ca,
}

impl LocationError {
    /// The field it is about.
    #[must_use]
    pub fn field(&self) -> &'static str {
        match self {
            Self::Kind => LOCATION,
            Self::Missing(f) | Self::NotTaken(f) => f,
            Self::Bucket => BUCKET,
            Self::Prefix => PREFIX,
            Self::Endpoint => ENDPOINT,
            Self::Region => REGION,
            Self::Ca => CA,
        }
    }
}

impl Location {
    /// The location a files source's `fields` say, `secrets` naming the
    /// secret keys it has (values never read here).
    pub fn of(
        fields: &BTreeMap<String, String>,
        secrets: &[&str],
    ) -> Result<Self, Vec<LocationError>> {
        let get = |k: &str| fields.get(k).map(String::as_str);
        let mut errors = Vec::new();
        let kind = get(LOCATION).unwrap_or("landing");
        let prefix = || match get(PREFIX).map(normal_prefix) {
            None => Ok(String::new()),
            Some(Some(p)) => Ok(p),
            Some(None) => Err(LocationError::Prefix),
        };
        let bucket = |errors: &mut Vec<LocationError>| match get(BUCKET) {
            None => {
                errors.push(LocationError::Missing(BUCKET));
                String::new()
            }
            Some(b) => {
                if !may_be_bucket(b) {
                    errors.push(LocationError::Bucket);
                }
                b.to_string()
            }
        };
        let located = match kind {
            "landing" => {
                for f in [BUCKET, PREFIX, ENDPOINT, REGION, CA] {
                    if get(f).is_some() {
                        errors.push(LocationError::NotTaken(field_name(f)));
                    }
                }
                Self::Landing
            }
            "lake" => {
                let bucket = bucket(&mut errors);
                for f in [ENDPOINT, REGION, CA] {
                    if get(f).is_some() {
                        errors.push(LocationError::NotTaken(field_name(f)));
                    }
                }
                let prefix = prefix().unwrap_or_else(|e| {
                    errors.push(e);
                    String::new()
                });
                Self::Lake { bucket, prefix }
            }
            "s3" => {
                let bucket = bucket(&mut errors);
                let prefix = prefix().unwrap_or_else(|e| {
                    errors.push(e);
                    String::new()
                });
                let endpoint = match get(ENDPOINT) {
                    None => {
                        errors.push(LocationError::Missing(ENDPOINT));
                        String::new()
                    }
                    Some(e) => normal_endpoint(e).unwrap_or_else(|| {
                        errors.push(LocationError::Endpoint);
                        e.to_string()
                    }),
                };
                let region = get(REGION).unwrap_or("us-east-1");
                if !valid_region(region) {
                    errors.push(LocationError::Region);
                }
                let ca = get(CA).map(str::to_string);
                if ca.as_deref().is_some_and(|c| !valid_ca(c)) {
                    errors.push(LocationError::Ca);
                }
                Self::S3 {
                    endpoint,
                    region: region.to_string(),
                    bucket,
                    prefix,
                    ca,
                }
            }
            _ => {
                errors.push(LocationError::Kind);
                Self::Landing
            }
        };
        let needs_keys = matches!(located, Self::S3 { .. });
        for key in [ACCESS_KEY, SECRET_KEY] {
            let has = secrets.contains(&key);
            if needs_keys && !has {
                errors.push(LocationError::Missing(field_name(key)));
            } else if !needs_keys && has {
                errors.push(LocationError::NotTaken(field_name(key)));
            }
        }
        if errors.is_empty() {
            Ok(located)
        } else {
            Err(errors)
        }
    }

    /// Whether files may be uploaded to it through the platform: the
    /// landing only (quality never writes into a bucket it does not own).
    #[must_use]
    pub fn takes_uploads(&self) -> bool {
        matches!(self, Self::Landing)
    }

    /// Its name as the field says it.
    #[must_use]
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Landing => "landing",
            Self::Lake { .. } => "lake",
            Self::S3 { .. } => "s3",
        }
    }

    /// Its bucket and prefix, out of the landing.
    #[must_use]
    pub fn bucket_prefix(&self) -> Option<(&str, &str)> {
        match self {
            Self::Landing => None,
            Self::Lake { bucket, prefix } | Self::S3 { bucket, prefix, .. } => {
                Some((bucket, prefix))
            }
        }
    }
}

fn field_name(f: &str) -> &'static str {
    [
        LOCATION, BUCKET, PREFIX, ENDPOINT, REGION, CA, ACCESS_KEY, SECRET_KEY,
    ]
    .into_iter()
    .find(|k| *k == f)
    .unwrap_or(LOCATION)
}

/// Whether `bucket` may be a location's: a bucket's name (3 to 63 of
/// `a-z`, `0-9`, `-`, `.`, starting and ending with a letter or digit) and
/// not one of the platform's own (`qd-…`).
#[must_use]
pub fn may_be_bucket(bucket: &str) -> bool {
    let b = bucket.as_bytes();
    (3..=63).contains(&b.len())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'-' | b'.'))
        && b[0].is_ascii_alphanumeric()
        && b[b.len() - 1].is_ascii_alphanumeric()
        && !bucket.contains("..")
        && !bucket.starts_with("qd-")
}

/// A prefix as kept: without a leading `/`, ending in `/` (empty: the
/// whole bucket); parts of `[A-Za-z0-9._-]`, never empty, `.` or `..`; at
/// most [`MAX_PREFIX`] bytes. `None` when it cannot be one.
#[must_use]
pub fn normal_prefix(raw: &str) -> Option<String> {
    let inner = raw.trim().trim_matches('/');
    if inner.is_empty() {
        return Some(String::new());
    }
    let ok = inner.split('/').all(|part| {
        !part.is_empty()
            && part != "."
            && part != ".."
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    });
    let kept = format!("{inner}/");
    (ok && kept.len() <= MAX_PREFIX).then_some(kept)
}

/// An endpoint as kept: `https://host[:port]` or `http://host[:port]`,
/// no path, query, user or fragment; the host's letters lower-cased.
#[must_use]
pub fn normal_endpoint(raw: &str) -> Option<String> {
    let raw = raw.trim().trim_end_matches('/');
    let (scheme, rest) = raw.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "https" && scheme != "http" {
        return None;
    }
    let (host, port) = match rest.rsplit_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (rest, None),
    };
    let host_ok = !host.is_empty()
        && host.len() <= 253
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.'))
        && !host.starts_with(['-', '.'])
        && !host.ends_with(['-', '.']);
    let port_ok = port.is_none_or(|p| p.parse::<u16>().is_ok_and(|n| n > 0));
    (host_ok && port_ok).then(|| {
        let host = host.to_ascii_lowercase();
        match port {
            Some(p) => format!("{scheme}://{host}:{p}"),
            None => format!("{scheme}://{host}"),
        }
    })
}

/// Whether `region` is a region's name: 1 to 32 of `a-z`, `0-9`, `-`.
#[must_use]
pub fn valid_region(region: &str) -> bool {
    (1..=32).contains(&region.len())
        && region
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Whether `ca` is PEM text holding one or more certificates, at most
/// [`MAX_CA`] bytes, printable ASCII and line breaks only.
#[must_use]
pub fn valid_ca(ca: &str) -> bool {
    ca.len() <= MAX_CA
        && ca.contains("-----BEGIN CERTIFICATE-----")
        && ca.contains("-----END CERTIFICATE-----")
        && ca
            .bytes()
            .all(|b| b == b'\n' || b == b'\r' || (0x20..0x7f).contains(&b))
}

/// An object of a location as listed: its key, size, ETag and when it was
/// last written (RFC 3339 as the store says it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub key: String,
    pub size: u64,
    pub etag: String,
    pub modified: String,
}

/// A file as quality knows it of a location: its name, the object it was
/// read from as listed then, and whether it was gone from the bucket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Known {
    pub name: String,
    pub size: u64,
    pub etag: String,
    pub modified: String,
    pub gone: bool,
}

/// Why a listed object is not read as a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Skip {
    /// A part of its name cannot be a file's or a folder's (a sign, a
    /// leading dot, too long).
    Name,
    /// More than [`MAX_DEPTH`] folders under the prefix.
    Depth,
    /// Its extension is a format files sources do not read (Parquet, PDF,
    /// an archive, an image, a document).
    Format,
}

impl Skip {
    /// The snake_case code the API and texts use.
    #[must_use]
    pub fn code(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Depth => "depth",
            Self::Format => "format",
        }
    }
}

/// An object a listing does not read: its name under the prefix and why.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Skipped {
    pub name: String,
    pub reason: Skip,
}

/// How many folders under its prefix a location is read to.
pub const MAX_DEPTH: usize = 5;

/// The longest name under a prefix (bytes): a key is at most 1024 bytes
/// and a prefix [`MAX_PREFIX`].
pub const MAX_LISTED_NAME: usize = 512;

/// Extensions of formats a files source never reads, so a listing names
/// them instead of reading them (their content would be refused anyway).
const UNREAD: [&str; 23] = [
    "parquet", "pdf", "zip", "gz", "tgz", "bz2", "xz", "7z", "rar", "tar", "doc", "docx", "ppt",
    "pptx", "png", "jpg", "jpeg", "gif", "bmp", "tif", "tiff", "exe", "xlsb",
];

/// Whether `name`'s extension is a format files sources do not read.
#[must_use]
pub fn unread_format(name: &str) -> bool {
    let base = name.rsplit('/').next().unwrap_or(name);
    base.rsplit_once('.').is_some_and(|(stem, ext)| {
        !stem.is_empty() && UNREAD.contains(&ext.to_ascii_lowercase().as_str())
    })
}

/// Whether `name`, an object's key without the prefix, may be read as a
/// file, else why not: each `/`-separated part valid by `valid_part` (a
/// file name's rules), at most [`MAX_DEPTH`] folders, at most
/// [`MAX_LISTED_NAME`] bytes, not a format never read. Pure.
pub fn verdict(name: &str, valid_part: impl Fn(&str) -> bool) -> Option<Skip> {
    let parts: Vec<&str> = name.split('/').collect();
    if name.len() > MAX_LISTED_NAME || !parts.iter().all(|p| valid_part(p)) {
        Some(Skip::Name)
    } else if parts.len() > MAX_DEPTH + 1 {
        Some(Skip::Depth)
    } else if unread_format(name) {
        Some(Skip::Format)
    } else {
        None
    }
}

/// What a listing changed against what was known.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Changes {
    /// Names never seen: read now (their content's SHA-256 on read).
    pub new: Vec<Listed>,
    /// Names whose object changed (ETag, size or time): read now; other
    /// content is the name's new file (it replaces the one before).
    pub changed: Vec<Listed>,
    /// Names gone before and back as they were.
    pub back: Vec<String>,
    /// Names known and no longer in the bucket: recorded as gone, their
    /// loaded rows kept.
    pub gone: Vec<String>,
    /// Names unchanged.
    pub unchanged: usize,
    /// Objects under the prefix not read, by name and why.
    pub skipped: Vec<Skipped>,
}

/// What a listing of the location at `prefix` changed against `known`;
/// `verdict` says why an object's name is not read as a file's (none: it
/// is). A folder's marker (a key ending in `/`) and a key outside the
/// prefix are left out. Pure.
pub fn reconcile(
    prefix: &str,
    known: &[Known],
    listed: &[Listed],
    verdict: impl Fn(&str) -> Option<Skip>,
) -> Changes {
    let known: BTreeMap<&str, &Known> = known.iter().map(|k| (k.name.as_str(), k)).collect();
    let mut seen: BTreeMap<&str, ()> = BTreeMap::new();
    let mut changes = Changes::default();
    for l in listed {
        let Some(name) = l.key.strip_prefix(prefix) else {
            continue;
        };
        if name.is_empty() || name.ends_with('/') {
            continue;
        }
        if let Some(reason) = verdict(name) {
            changes.skipped.push(Skipped {
                name: name.to_string(),
                reason,
            });
            continue;
        }
        if seen.insert(name, ()).is_some() {
            continue;
        }
        match known.get(name) {
            None => changes.new.push(l.clone()),
            Some(k) if k.etag == l.etag && k.size == l.size && k.modified == l.modified => {
                if k.gone {
                    changes.back.push(name.to_string());
                } else {
                    changes.unchanged += 1;
                }
            }
            Some(_) => changes.changed.push(l.clone()),
        }
    }
    for (name, k) in known {
        if !k.gone && !seen.contains_key(name) {
            changes.gone.push(name.to_string());
        }
    }
    changes
}

/// A location object's name: its key without the prefix (folders below
/// the prefix kept); none for a folder's marker or a key outside it.
#[must_use]
pub fn name_of<'a>(prefix: &str, key: &'a str) -> Option<&'a str> {
    key.strip_prefix(prefix)
        .filter(|n| !n.is_empty() && !n.ends_with('/'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn fields(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect()
    }

    #[test]
    fn a_source_without_a_location_lands_as_before() {
        assert_eq!(Location::of(&fields(&[]), &[]), Ok(Location::Landing));
        let desc = fields(&[("description", "x"), ("retention_days", "90")]);
        assert_eq!(Location::of(&desc, &[]), Ok(Location::Landing));
        assert!(Location::Landing.takes_uploads());
        let bad = Location::of(&fields(&[("bucket", "files")]), &[]).unwrap_err();
        assert_eq!(bad, vec![LocationError::NotTaken(BUCKET)]);
    }

    #[test]
    fn a_lake_location_is_a_data_bucket_and_a_folder() {
        let f = fields(&[
            ("location", "lake"),
            ("bucket", "files"),
            ("prefix", "/ventas/2026"),
        ]);
        let l = Location::of(&f, &[]).unwrap();
        assert_eq!(
            l,
            Location::Lake {
                bucket: "files".into(),
                prefix: "ventas/2026/".into()
            }
        );
        assert!(!l.takes_uploads());
        for bucket in ["qd-lake", "qd-store-core-backups", "Files", "ab", "a..b"] {
            let f = fields(&[("location", "lake"), ("bucket", bucket)]);
            assert_eq!(
                Location::of(&f, &[]),
                Err(vec![LocationError::Bucket]),
                "{bucket}"
            );
        }
        let keys = Location::of(
            &fields(&[("location", "lake"), ("bucket", "files")]),
            &["access_key"],
        );
        assert_eq!(keys, Err(vec![LocationError::NotTaken(ACCESS_KEY)]));
    }

    #[test]
    fn an_s3_location_needs_its_endpoint_and_keys() {
        let f = fields(&[
            ("location", "s3"),
            ("endpoint", "HTTPS://Store.Example:9000/"),
            ("bucket", "entregas"),
        ]);
        let l = Location::of(&f, &[ACCESS_KEY, SECRET_KEY]).unwrap();
        assert_eq!(
            l,
            Location::S3 {
                endpoint: "https://store.example:9000".into(),
                region: "us-east-1".into(),
                bucket: "entregas".into(),
                prefix: String::new(),
                ca: None
            }
        );
        let missing = Location::of(&f, &[ACCESS_KEY]).unwrap_err();
        assert_eq!(missing, vec![LocationError::Missing(SECRET_KEY)]);
        for bad in [
            "ftp://x",
            "https://",
            "https://a/b",
            "https://user@x",
            "https://x:0",
            "https://x:99999",
            "x:9000",
        ] {
            assert_eq!(normal_endpoint(bad), None, "{bad}");
        }
        let ca = fields(&[
            ("location", "s3"),
            ("endpoint", "http://10.0.0.1:9000"),
            ("bucket", "entregas"),
            ("ca", "not a pem"),
        ]);
        assert_eq!(
            Location::of(&ca, &[ACCESS_KEY, SECRET_KEY]),
            Err(vec![LocationError::Ca])
        );
        let unknown = Location::of(&fields(&[("location", "ftp")]), &[]);
        assert_eq!(unknown, Err(vec![LocationError::Kind]));
    }

    #[test]
    fn prefixes_never_climb_out() {
        assert_eq!(normal_prefix(""), Some(String::new()));
        assert_eq!(normal_prefix("/"), Some(String::new()));
        assert_eq!(normal_prefix("a/b"), Some("a/b/".into()));
        for bad in ["a//b", "../x", "a/./b", "a b", "a*", "ñ"] {
            assert_eq!(normal_prefix(bad), None, "{bad}");
        }
    }

    fn listed(key: &str, etag: &str) -> Listed {
        Listed {
            key: key.into(),
            size: 10,
            etag: etag.into(),
            modified: "2026-12-22T10:00:00Z".into(),
        }
    }

    fn known(name: &str, etag: &str, gone: bool) -> Known {
        Known {
            name: name.into(),
            size: 10,
            etag: etag.into(),
            modified: "2026-12-22T10:00:00Z".into(),
            gone,
        }
    }

    #[test]
    fn a_listing_says_new_changed_gone_and_back() {
        let k = [
            known("a.csv", "1", false),
            known("b.csv", "1", false),
            known("c.csv", "1", false),
            known("d.csv", "1", true),
        ];
        let l = [
            listed("p/a.csv", "1"),
            listed("p/b.csv", "2"),
            listed("p/d.csv", "1"),
            listed("p/e.csv", "1"),
            listed("p/sub/f.csv", "1"),
            listed("p/sub/", "1"),
            listed("p/bad'name.csv", "1"),
            listed("p/m.parquet", "1"),
            listed("p/1/2/3/4/5/6/x.csv", "1"),
        ];
        let c = reconcile("p/", &k, &l, |n| verdict(n, |p| !p.contains('\'')));
        assert_eq!(c.unchanged, 1);
        assert_eq!(
            c.changed.iter().map(|l| l.key.as_str()).collect::<Vec<_>>(),
            ["p/b.csv"]
        );
        assert_eq!(
            c.new.iter().map(|l| l.key.as_str()).collect::<Vec<_>>(),
            ["p/e.csv", "p/sub/f.csv"]
        );
        assert_eq!(c.gone, ["c.csv"]);
        assert_eq!(c.back, ["d.csv"]);
        let skipped: Vec<(&str, Skip)> = c
            .skipped
            .iter()
            .map(|s| (s.name.as_str(), s.reason))
            .collect();
        assert_eq!(
            skipped,
            [
                ("bad'name.csv", Skip::Name),
                ("m.parquet", Skip::Format),
                ("1/2/3/4/5/6/x.csv", Skip::Depth)
            ]
        );
        assert_eq!(name_of("p/", "p/sub/f.csv"), Some("sub/f.csv"));
        assert_eq!(name_of("p/", "p/sub/"), None);
        assert_eq!(name_of("p/", "p/a.csv"), Some("a.csv"));
    }

    proptest! {
        /// Every known file not gone is exactly one of unchanged, changed
        /// or gone; every listed name right under the prefix is one of
        /// new, changed, back, unchanged or skipped.
        #[test]
        fn a_listing_accounts_for_every_file(
            known_names in prop::collection::btree_map("[a-e]", (0u8..3, any::<bool>()), 0..5),
            listed_names in prop::collection::btree_map("[a-g]", 0u8..3, 0..6),
        ) {
            let k: Vec<Known> = known_names.iter().map(|(n, (e, g))| known(n, &e.to_string(), *g)).collect();
            let l: Vec<Listed> = listed_names.iter().map(|(n, e)| listed(&format!("x/{n}"), &e.to_string())).collect();
            let c = reconcile("x/", &k, &l, |n| (n == "g").then_some(Skip::Name));
            let live = k.iter().filter(|k| !k.gone).count();
            let live_listed = k.iter().filter(|k| !k.gone && listed_names.contains_key(&k.name)).count();
            prop_assert_eq!(c.gone.len(), live - live_listed);
            prop_assert_eq!(
                c.new.len() + c.changed.len() + c.back.len() + c.unchanged + c.skipped.len(),
                l.len()
            );
            for g in &c.gone {
                prop_assert!(!listed_names.contains_key(g));
            }
        }

        /// A kept prefix is kept again unchanged and never holds `..`.
        #[test]
        fn a_kept_prefix_is_stable(p in "[a-z./_-]{0,20}") {
            if let Some(kept) = normal_prefix(&p) {
                prop_assert_eq!(normal_prefix(&kept), Some(kept.clone()));
                prop_assert!(kept.split('/').all(|x| x != ".." && x != "."));
                prop_assert!(kept.is_empty() || kept.ends_with('/'));
            }
        }

        /// A name the verdict reads is never deeper than the limit nor
        /// holds an invalid part; a folder's name never decides a format.
        #[test]
        fn a_read_name_is_within_the_limits(parts in prop::collection::vec("[a-z.']{1,6}", 1..9)) {
            let name = parts.join("/");
            if verdict(&name, |p| !p.contains('\'') && !p.starts_with('.')).is_none() {
                prop_assert!(parts.len() <= MAX_DEPTH + 1);
                prop_assert!(parts.iter().all(|p| !p.contains('\'')));
                prop_assert!(!unread_format(&name));
            }
            let in_folder = format!("x.pdf/{}", parts.last().unwrap());
            prop_assert_eq!(unread_format(&in_folder), unread_format(parts.last().unwrap()));
        }
    }

    #[test]
    fn formats_never_read_are_named_by_extension() {
        for n in ["a.parquet", "b/c.PDF", "d.zip", "e.tar.gz", "f.png"] {
            assert!(unread_format(n), "{n}");
        }
        for n in [
            "a.csv",
            "b.txt",
            "c.tsv",
            "d.xlsx",
            "e.ods",
            "f.xls",
            ".pdf",
            "g",
            "README.md",
        ] {
            assert!(!unread_format(n), "{n}");
        }
    }
}

//! A files source's sets and their format versions (decision 0114,
//! amendment of 2026-12-24), the shell around [`quality_files::sets`]:
//!
//! | Table | Row |
//! |---|---|
//! | `quality.source_file_layouts` | a set: its rule (folder, pattern), its table (every version's columns), `on_change` |
//! | `quality.source_file_layout_versions` | each version of its format, by number (newest last) |
//! | `quality.file_checks` | a file's verdict in a set: `matches`, `changed`, `accepted`, `discarded` |
//!
//! Every current file a set takes is checked when its source is listed,
//! when it lands, before a cut picks, and when the page asks
//! ([`check_pending`]), and when it arrives (the lake's event); a changed
//! file is logged once at WARN ("a file's structure changed", with source,
//! set, file, code and columns), which Grafana's `file_structure_changed`
//! alert counts: once per set and content, however often its verdict is
//! taken again (`quality.file_changes_logged`). Names only, never a value.

use std::collections::BTreeMap;

use quality_files::sets::{self, Change, Verdict};
use quality_files::Layout;
use serde::Serialize;
use sqlx::{PgPool, Postgres, Transaction};
use utoipa::ToSchema;

use crate::files_api::LakeFiles;

/// A version of a set's format: its number, layout and fingerprint.
pub type Version = (i32, Layout, String);

/// A set: its rule, its table and its versions, newest first.
#[derive(Debug, Clone)]
pub struct Set {
    pub series: String,
    pub part: String,
    pub folder: String,
    pub pattern: Option<String>,
    pub on_change: String,
    /// `schedule` or `arrival`: when its datasets are cut.
    pub on_arrival: String,
    pub table: Layout,
    /// `(version, layout, fingerprint)`, newest first (never empty).
    pub versions: Vec<(i32, Layout, String)>,
}

impl Set {
    /// The rule that takes its files.
    #[must_use]
    pub fn rule(&self) -> sets::Rule<'_> {
        sets::Rule {
            folder: &self.folder,
            pattern: self.pattern.as_deref(),
        }
    }

    /// Its versions as [`sets::verdict`] takes them.
    #[must_use]
    pub fn as_versions(&self) -> Vec<(i32, &Layout)> {
        self.versions.iter().map(|(v, l, _)| (*v, l)).collect()
    }

    /// A version by number.
    #[must_use]
    pub fn version(&self, v: i32) -> Option<&(i32, Layout, String)> {
        self.versions.iter().find(|(n, _, _)| *n == v)
    }

    /// Whether a cut stops on a changed file instead of skipping it.
    #[must_use]
    pub fn stops(&self) -> bool {
        self.on_change == "stop"
    }
}

type SetRow = (
    String,
    String,
    String,
    Option<String>,
    String,
    String,
    sqlx::types::Json<Layout>,
);

/// The sets of `source` (one `(series, part)` when `only`), with their
/// versions; a set saved before versions existed reads its layout as v1.
pub async fn sets(
    pool: &PgPool,
    source: &str,
    only: Option<(&str, &str)>,
) -> Result<Vec<Set>, sqlx::Error> {
    let rows: Vec<SetRow> = sqlx::query_as(
        "SELECT series, part, folder, pattern, on_change, on_arrival, layout
           FROM quality.source_file_layouts
          WHERE source = $1 AND ($2::text IS NULL OR (series = $2 AND part = $3))
          ORDER BY series, part",
    )
    .bind(source)
    .bind(only.map(|o| o.0))
    .bind(only.map(|o| o.1))
    .fetch_all(pool)
    .await?;
    let versions: Vec<(String, String, i32, sqlx::types::Json<Layout>, String)> = sqlx::query_as(
        "SELECT series, part, version, layout, fingerprint
           FROM quality.source_file_layout_versions WHERE source = $1
          ORDER BY series, part, version DESC",
    )
    .bind(source)
    .fetch_all(pool)
    .await?;
    let mut by: BTreeMap<(String, String), Vec<Version>> = BTreeMap::new();
    for (s, p, v, l, f) in versions {
        by.entry((s, p)).or_default().push((v, l.0, f));
    }
    Ok(rows
        .into_iter()
        .map(
            |(series, part, folder, pattern, on_change, on_arrival, table)| {
                let versions = by
                    .remove(&(series.clone(), part.clone()))
                    .unwrap_or_else(|| {
                        let fp = crate::files::layout_fingerprint(&table.0);
                        vec![(1, table.0.clone(), fp)]
                    });
                Set {
                    series,
                    part,
                    folder,
                    pattern,
                    on_change,
                    on_arrival,
                    table: table.0,
                    versions,
                }
            },
        )
        .collect())
}

/// One set, if saved.
pub async fn set(
    pool: &PgPool,
    source: &str,
    series: &str,
    part: &str,
) -> Result<Option<Set>, sqlx::Error> {
    Ok(sets(pool, source, Some((series, part))).await?.pop())
}

/// A file's verdict in a set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Check {
    pub name: String,
    pub sha256: String,
    /// `matches`, `changed`, `accepted` or `discarded`.
    pub state: String,
    /// The version that reads it (`matches`, `accepted`).
    pub version: Option<i32>,
    /// What changed (`changed`, and kept once resolved).
    #[schema(value_type = Option<Object>)]
    pub change: Option<serde_json::Value>,
    pub resolved_by: Option<String>,
    /// The checker's build that took it ([`quality_files::CHECKER`]).
    #[serde(skip)]
    pub checker: String,
}

impl Check {
    /// Whether it stands for this build: a person's (`accepted`,
    /// `discarded`), or the checker's own; else it is taken again.
    #[must_use]
    pub fn current(&self) -> bool {
        matches!(self.state.as_str(), "accepted" | "discarded")
            || self.checker == quality_files::CHECKER
    }

    /// Whether a cut may read it, and under which version.
    #[must_use]
    pub fn readable(&self) -> Option<i32> {
        matches!(self.state.as_str(), "matches" | "accepted")
            .then_some(self.version)
            .flatten()
    }

    /// Its change, typed.
    #[must_use]
    pub fn changed(&self) -> Option<Change> {
        (self.state == "changed")
            .then(|| serde_json::from_value(self.change.clone()?).ok())
            .flatten()
    }
}

/// The verdicts of a set's files (one set) or the source's (all), by set
/// then name and content.
pub async fn checks(
    pool: &PgPool,
    source: &str,
    only: Option<(&str, &str)>,
) -> Result<BTreeMap<(String, String), Vec<Check>>, sqlx::Error> {
    type Row = (
        String,
        String,
        String,
        String,
        String,
        Option<i32>,
        Option<serde_json::Value>,
        Option<String>,
        String,
    );
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT series, part, name, sha256, state, version, change, resolved_by, checker
           FROM quality.file_checks
          WHERE source = $1 AND ($2::text IS NULL OR (series = $2 AND part = $3))",
    )
    .bind(source)
    .bind(only.map(|o| o.0))
    .bind(only.map(|o| o.1))
    .fetch_all(pool)
    .await?;
    let mut out: BTreeMap<(String, String), Vec<Check>> = BTreeMap::new();
    for (s, p, name, sha256, state, version, change, resolved_by, checker) in rows {
        out.entry((s, p)).or_default().push(Check {
            name,
            sha256,
            state,
            version,
            change,
            resolved_by,
            checker,
        });
    }
    Ok(out)
}

/// A file's first bytes, or a workbook whole.
#[derive(Debug)]
pub enum Sample {
    Text(Vec<u8>),
    Book(Vec<u8>),
}

/// Reads what checking a file needs: its first bytes, or the whole of a
/// workbook (at most `MAX_WORKBOOK`). `None`: no such object.
pub async fn sample(store: &dyn LakeFiles, key: &str) -> Result<Option<Sample>, String> {
    let Some(head) = store
        .head_bytes(key, quality_files::SAMPLE_BYTES as u64)
        .await?
    else {
        return Ok(None);
    };
    if !quality_files::sheet::is_workbook(&head) {
        return Ok(Some(Sample::Text(head)));
    }
    let path = crate::files_api::spool_dir().join(format!("check-{}", uuid::Uuid::new_v4()));
    let got = store.get_file(key, &path).await;
    let read = match got {
        Ok(true) => match tokio::fs::metadata(&path).await {
            Ok(m) if m.len() > quality_files::sheet::MAX_WORKBOOK => Ok(Some(Vec::new())),
            Ok(_) => tokio::fs::read(&path)
                .await
                .map(Some)
                .map_err(|e| e.to_string()),
            Err(e) => Err(e.to_string()),
        },
        Ok(false) => Ok(None),
        Err(e) => Err(e),
    };
    let _ = tokio::fs::remove_file(&path).await;
    Ok(read?.map(Sample::Book))
}

/// A file against a set's versions (pure but for the workbook's reading).
#[must_use]
pub fn judge(set: &Set, sample: &Sample) -> Verdict {
    let versions = set.as_versions();
    match sample {
        Sample::Text(head) => {
            if quality_files::binary_format(head).is_some() {
                return unreadable(quality_files::LayoutCode::FileUnreadable);
            }
            sets::verdict(&versions, head)
        }
        Sample::Book(bytes) => {
            let mut sheets: BTreeMap<String, Option<quality_files::sheet::Sheet>> = BTreeMap::new();
            for (_, l) in &versions {
                for name in l.sheets() {
                    if sheets.contains_key(name) {
                        continue;
                    }
                    match quality_files::sheet::read(bytes, name) {
                        Ok(s) => {
                            sheets.insert(name.to_string(), s);
                        }
                        Err(code) => return unreadable(code),
                    }
                }
            }
            sets::verdict_sheet(&versions, |name| sheets.get(name).and_then(Option::as_ref))
        }
    }
}

fn unreadable(code: quality_files::LayoutCode) -> Verdict {
    Verdict::Changed(Change {
        code: code.code().into(),
        ..Change::default()
    })
}

/// What [`check_pending`] did.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
pub struct Checked {
    pub checked: usize,
    pub changed: usize,
    /// Files left for a later call (past `limit`).
    pub left: usize,
}

/// Checks every current file of `source` (of one set when `only`) that a
/// set takes and has no verdict there for its content, up to `limit`
/// files read. A changed file is logged at WARN once (its verdict kept).
pub async fn check_pending(
    pool: &PgPool,
    source: &str,
    store: &dyn LakeFiles,
    only: Option<(&str, &str)>,
    limit: usize,
) -> Result<Checked, String> {
    let all = sets(pool, source, only).await.map_err(|e| e.to_string())?;
    if all.is_empty() {
        return Ok(Checked::default());
    }
    let known = checks(pool, source, only)
        .await
        .map_err(|e| e.to_string())?;
    let files: Vec<(String, String, String, String)> = sqlx::query_as(
        "SELECT folder, name, sha256, key FROM quality.source_files
          WHERE source = $1 AND state = 'current' ORDER BY seq",
    )
    .bind(source)
    .fetch_all(pool)
    .await
    .map_err(|e| e.to_string())?;
    let mut out = Checked::default();
    for (folder, name, sha256, key) in files {
        let due: Vec<&Set> = all
            .iter()
            .filter(|s| s.rule().takes(&folder, &name))
            .filter(|s| {
                !known
                    .get(&(s.series.clone(), s.part.clone()))
                    .is_some_and(|c| {
                        c.iter()
                            .any(|c| c.name == name && c.sha256 == sha256 && c.current())
                    })
            })
            .collect();
        if due.is_empty() {
            continue;
        }
        if out.checked >= limit {
            out.left += 1;
            continue;
        }
        let Some(sample) = sample(store, &key).await? else {
            continue;
        };
        out.checked += 1;
        for s in due {
            let verdict = judge(s, &sample);
            if record(pool, source, s, (&name, &sha256), &verdict)
                .await
                .map_err(|e| e.to_string())?
            {
                out.changed += 1;
            }
        }
    }
    Ok(out)
}

/// Keeps a verdict (a second one for the same file is ignored); `true`
/// when it is a change newly recorded (logged).
async fn record(
    pool: &PgPool,
    source: &str,
    s: &Set,
    (name, sha256): (&str, &str),
    verdict: &Verdict,
) -> Result<bool, sqlx::Error> {
    let (state, version, change) = match verdict {
        Verdict::Matches { version } => ("matches", Some(*version), None),
        Verdict::Changed(c) => ("changed", None, serde_json::to_value(c).ok()),
    };
    // A verdict another build of the checker took is taken again; a
    // person's (`accepted`, `discarded`) stays.
    let new = sqlx::query(
        "INSERT INTO quality.file_checks
                (source, series, part, name, sha256, state, version, change, checker)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
         ON CONFLICT (source, series, part, name, sha256) DO UPDATE
            SET state = EXCLUDED.state, version = EXCLUDED.version, change = EXCLUDED.change,
                checker = EXCLUDED.checker, checked_at = now()
          WHERE quality.file_checks.state IN ('matches', 'changed')
            AND quality.file_checks.checker <> EXCLUDED.checker",
    )
    .bind(source)
    .bind(&s.series)
    .bind(&s.part)
    .bind(name)
    .bind(sha256)
    .bind(state)
    .bind(version)
    .bind(&change)
    .bind(quality_files::CHECKER)
    .execute(pool)
    .await?
    .rows_affected()
        > 0;
    if let (true, Verdict::Changed(c)) = (new, verdict) {
        if !first_time(pool, source, s, (name, sha256)).await? {
            return Ok(true);
        }
        tracing::warn!(
            source,
            series = s.series,
            part = s.part,
            file = name,
            error = c.code,
            cause = c.line(),
            on_change = s.on_change,
            "a file's structure changed"
        );
    }
    Ok(new && matches!(verdict, Verdict::Changed(_)))
}

/// Whether this file's change in the set is logged for the first time: a
/// verdict taken again (a new version of the format, a set saved again)
/// does not log, nor alert, the same file twice.
async fn first_time(
    pool: &PgPool,
    source: &str,
    s: &Set,
    (name, sha256): (&str, &str),
) -> Result<bool, sqlx::Error> {
    Ok(sqlx::query(
        "INSERT INTO quality.file_changes_logged (source, series, part, name, sha256)
         VALUES ($1, $2, $3, $4, $5) ON CONFLICT DO NOTHING",
    )
    .bind(source)
    .bind(&s.series)
    .bind(&s.part)
    .bind(name)
    .bind(sha256)
    .execute(pool)
    .await?
    .rows_affected()
        > 0)
}

/// A set's format saved again by a person (the explorer's layout step):
/// it is the set's only version now, and every file is checked again
/// under it, as when it was first saved.
pub async fn reset_versions(
    tx: &mut Transaction<'_, Postgres>,
    (source, series, part): (&str, &str, &str),
    layout: &Layout,
    (from_file, by): (Option<&str>, &str),
) -> Result<(), sqlx::Error> {
    let next: i32 = sqlx::query_scalar(
        "SELECT coalesce(max(version), 0) + 1 FROM quality.source_file_layout_versions
          WHERE source = $1 AND series = $2 AND part = $3",
    )
    .bind(source)
    .bind(series)
    .bind(part)
    .fetch_one(&mut **tx)
    .await?;
    for table in ["source_file_layout_versions", "file_checks"] {
        sqlx::query(&format!(
            "DELETE FROM quality.{table} WHERE source = $1 AND series = $2 AND part = $3"
        ))
        .bind(source)
        .bind(series)
        .bind(part)
        .execute(&mut **tx)
        .await?;
    }
    add_version(tx, (source, series, part), next, layout, (from_file, by)).await
}

/// Adds version `version` of a set's format.
pub async fn add_version(
    tx: &mut Transaction<'_, Postgres>,
    (source, series, part): (&str, &str, &str),
    version: i32,
    layout: &Layout,
    (from_file, by): (Option<&str>, &str),
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO quality.source_file_layout_versions
            (source, series, part, version, layout, fingerprint, from_file, saved_by)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(source)
    .bind(series)
    .bind(part)
    .bind(version)
    .bind(sqlx::types::Json(layout))
    .bind(crate::files::layout_fingerprint(layout))
    .bind(from_file)
    .bind(by)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(text: &str) -> Layout {
        let mut l = quality_files::detect(text.as_bytes()).unwrap();
        l.confirm_all("a", "t");
        l
    }

    #[test]
    fn a_text_file_and_a_binary_one_are_judged_against_the_versions() {
        let v1 = layout("Id;Valor\n1;10\n2;20\n");
        let set = Set {
            series: "s".into(),
            part: "s".into(),
            folder: "files".into(),
            pattern: Some("a/*".into()),
            on_change: "skip".into(),
            on_arrival: "schedule".into(),
            table: v1.clone(),
            versions: vec![(1, v1, "f".into())],
        };
        assert_eq!(
            judge(&set, &Sample::Text(b"Id;Valor\n3;30\n".to_vec())),
            Verdict::Matches { version: 1 }
        );
        let Verdict::Changed(c) = judge(&set, &Sample::Text(b"PAR1\0\0\0binary".to_vec())) else {
            panic!("binary is a change");
        };
        assert_eq!(c.code, "file_unreadable");
        assert!(set.rule().takes("files", "a/b.csv"));
        assert!(!set.stops());
    }

    #[test]
    fn a_check_says_whether_a_cut_reads_it() {
        let c = |state: &str, version| Check {
            name: "a".into(),
            sha256: "x".into(),
            state: state.into(),
            version,
            change: Some(serde_json::json!({ "code": "file_new_columns", "columns": ["Z"] })),
            resolved_by: None,
            checker: String::new(),
        };
        assert_eq!(c("matches", Some(2)).readable(), Some(2));
        // Another build's verdict is taken again; a person's stays.
        assert!(!c("matches", Some(2)).current());
        assert!(!c("changed", None).current());
        assert!(c("accepted", Some(3)).current());
        let mine = Check {
            checker: quality_files::CHECKER.into(),
            ..c("changed", None)
        };
        assert!(mine.current());
        assert_eq!(c("accepted", Some(3)).readable(), Some(3));
        assert_eq!(c("changed", None).readable(), None);
        assert_eq!(c("discarded", None).readable(), None);
        assert_eq!(
            c("changed", None).changed().unwrap().columns,
            vec!["Z".to_string()]
        );
    }
}

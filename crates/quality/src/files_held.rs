//! A cut's files sorted by their verdicts (decision 0114, amendment of
//! 2026-12-24): those a cut may read (under the version that reads each),
//! those held out because their structure changed, and the discarded ones
//! left out. A set that stops on a change fails the cut instead
//! (`file_structure_changed`, naming the files and what changed).

use std::collections::BTreeMap;

use chrono::NaiveDate;
use quality_files::sets::Change;
use quality_files::{Arrived, Loaded};
use sqlx::PgPool;

use crate::files_convert::Failed;
use crate::files_sets::{Check, Set};

/// The class a cut fails with when a set stops on a changed file, or when
/// every file it could read is held out.
pub const CHANGED: &str = "file_structure_changed";

/// The arrived files, sorted.
#[derive(Debug, Default)]
pub struct Sorted {
    /// What the cut may choose from.
    pub usable: Vec<Arrived>,
    /// Held out: a changed structure no one resolved yet.
    pub held: Vec<(Arrived, Change)>,
    /// The version that reads each usable file checked, by name and content.
    pub versions: BTreeMap<(String, String), i32>,
}

/// Sorts `all` by `checks`: readable → usable under its version; changed
/// and never loaded → held; discarded → left out; never checked (a file
/// gone before it could be) → usable, read as it was converted.
#[must_use]
pub fn sort(all: &[Arrived], checks: &[Check], loaded: &[Loaded]) -> Sorted {
    let mut out = Sorted::default();
    for a in all {
        let check = checks
            .iter()
            .find(|c| c.name == a.name && c.sha256 == a.sha256);
        let was_loaded = loaded
            .iter()
            .any(|l| l.name == a.name && l.sha256 == a.sha256);
        match check {
            Some(c) if c.state == "discarded" => {}
            Some(c) => match (c.readable(), c.changed()) {
                (Some(v), _) => {
                    out.versions.insert((a.name.clone(), a.sha256.clone()), v);
                    out.usable.push(a.clone());
                }
                (None, Some(change)) if !was_loaded => out.held.push((a.clone(), change)),
                _ => out.usable.push(a.clone()),
            },
            None => out.usable.push(a.clone()),
        }
    }
    out
}

/// The failure that names the held files (at most five) and what changed.
#[must_use]
pub fn failure(held: &[(Arrived, Change)]) -> Failed {
    let mut lines: Vec<String> = held
        .iter()
        .take(5)
        .map(|(a, c)| format!("file {}: {}", a.name, c.line()))
        .collect();
    if held.len() > 5 {
        lines.push(format!("and {} more", held.len() - 5));
    }
    Failed::new(CHANGED, lines.join("; "))
}

/// A set that stops on a change, with held files: the cut's failure.
#[must_use]
pub fn stops(set: &Set, sorted: &Sorted, _all: &[Arrived]) -> Option<Failed> {
    (set.stops() && !sorted.held.is_empty()).then(|| failure(&sorted.held))
}

/// The set's files converted under any of its versions, by name and
/// content, with that version.
pub async fn converted_any(
    pool: &PgPool,
    source: &str,
    set: &Set,
) -> Result<BTreeMap<(String, String), i32>, sqlx::Error> {
    let rows: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT name, sha256, fingerprint FROM quality.file_conversions
          WHERE source = $1 AND series = $2 AND part = $3",
    )
    .bind(source)
    .bind(&set.series)
    .bind(&set.part)
    .fetch_all(pool)
    .await?;
    let by_fp: BTreeMap<&str, i32> = set
        .versions
        .iter()
        .map(|(v, _, f)| (f.as_str(), *v))
        .collect();
    Ok(rows
        .into_iter()
        .filter_map(|(n, s, f)| by_fp.get(f.as_str()).map(|v| ((n, s), *v)))
        .collect())
}

/// Lists the held files with the cut's picks (never loaded: no key), each
/// logged at WARN with the set and what changed.
pub async fn record(
    pool: &PgPool,
    (dataset, cut, run): (&str, NaiveDate, &str),
    source: &str,
    set: &Set,
    held: &[(Arrived, Change)],
) -> Result<(), sqlx::Error> {
    for (a, c) in held {
        sqlx::query(
            "INSERT INTO quality.file_picks (dataset, cut, run, name, sha256, seq, source, held)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8) ON CONFLICT DO NOTHING",
        )
        .bind(dataset)
        .bind(cut)
        .bind(run)
        .bind(&a.name)
        .bind(&a.sha256)
        .bind(i64::try_from(a.seq).unwrap_or(i64::MAX))
        .bind(source)
        .bind(serde_json::to_value(c).ok())
        .execute(pool)
        .await?;
        tracing::warn!(
            run,
            dataset,
            %cut,
            source,
            series = set.series,
            file = a.name,
            error = c.code,
            cause = c.line(),
            "a file held out of a cut: its structure changed"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arrived(name: &str, seq: u64) -> Arrived {
        Arrived {
            name: name.into(),
            sha256: format!("{name}-sha"),
            seq,
        }
    }

    fn check(name: &str, state: &str, version: Option<i32>) -> Check {
        Check {
            name: name.into(),
            sha256: format!("{name}-sha"),
            state: state.into(),
            version,
            change: Some(serde_json::json!({ "code": "source_column_gone", "columns": ["B"] })),
            resolved_by: None,
            checker: String::new(),
        }
    }

    #[test]
    fn files_are_sorted_by_their_verdicts() {
        let all = [
            arrived("a", 1),
            arrived("b", 2),
            arrived("c", 3),
            arrived("d", 4),
            arrived("e", 5),
        ];
        let checks = [
            check("a", "matches", Some(1)),
            check("b", "changed", None),
            check("c", "discarded", None),
            check("d", "accepted", Some(2)),
        ];
        let s = sort(&all, &checks, &[]);
        let names: Vec<&str> = s.usable.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["a", "d", "e"]);
        assert_eq!(s.held.len(), 1);
        assert_eq!(s.versions.get(&("d".into(), "d-sha".into())), Some(&2));
        let f = failure(&s.held);
        assert_eq!(f.class, CHANGED);
        assert_eq!(f.message, "file b: source_column_gone: B");
    }
}

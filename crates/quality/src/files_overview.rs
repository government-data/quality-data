//! A files source's page (decision 0114, amendment of 2026-12-24): where
//! its files are and whether that bucket is ready, its files with the sets
//! that take each and their verdicts, its sets with their counts and the
//! datasets mapping them, and the sets proposed for files no set takes.
//! Read only: names, counts and codes, never a row's value; a file's
//! header metadata (its header record's fields, decision 0114 amendment
//! of 2026-12-27) and control totals as its newest conversion read them.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::PgPool;
use utoipa::ToSchema;

use crate::files_location::LastListing;
use crate::files_sets::{self, Check, Set};

/// A file of the source, as the page lists it.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct OverviewFile {
    pub folder: String,
    pub name: String,
    pub size: i64,
    /// `current`, `replaced` or `gone`.
    pub state: String,
    #[schema(value_type = String, format = DateTime)]
    pub landed_at: DateTime<Utc>,
    /// How quality learnt of it: `event` (the lake told it), `listing` or
    /// `landing` (an upload); none before 2026-12-24.
    pub seen_by: Option<String>,
    /// The sets taking it (`series.part`): none, one or several.
    pub sets: Vec<String>,
    /// Its verdict in each set that checked it.
    pub checks: Vec<FileVerdict>,
    /// Its header's and trailer's fields, by `<record>.<field>` (a file
    /// converted before 2026-12-27: by `<field>`), as its newest conversion
    /// read them (none: not converted, or no such record).
    pub metadata: BTreeMap<String, String>,
    /// Its control totals against them, from the same conversion.
    pub controls: Vec<crate::files_cut_api::FileCheck>,
    /// `metadata` and the controls' values shown masked: no
    /// `quality:ViewPersonalData` on every dataset its sets map (on every
    /// dataset, when none maps them).
    #[serde(default)]
    pub masked: bool,
}

/// The datasets that read `f`: those mapping any of its sets.
#[must_use]
pub fn readers_of(o: &Overview, f: &OverviewFile) -> Vec<String> {
    let mut out: Vec<String> = o
        .sets
        .iter()
        .filter(|s| f.sets.contains(&format!("{}.{}", s.series, s.part)))
        .flat_map(|s| s.datasets.iter().cloned())
        .collect();
    out.sort();
    out.dedup();
    out
}

/// A file's verdict in one set.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct FileVerdict {
    /// `series.part`.
    pub set: String,
    #[serde(flatten)]
    pub check: Check,
}

/// A set, as the page lists it.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct OverviewSet {
    pub series: String,
    pub part: String,
    pub folder: String,
    pub pattern: Option<String>,
    /// `skip` or `stop`: what a cut does with a changed file.
    pub on_change: String,
    /// `schedule` or `arrival`: when its datasets are cut.
    pub on_arrival: String,
    /// The newest version's number, and how many there are.
    pub version: i32,
    pub versions: usize,
    /// Its table's columns (every version's), as Trino names them.
    pub columns: Vec<String>,
    /// The current files it takes, and how many of them are in each state
    /// (`unchecked`: not checked yet).
    pub files: usize,
    pub matches: usize,
    pub changed: usize,
    pub accepted: usize,
    pub discarded: usize,
    pub unchecked: usize,
    /// The datasets mapping it (none: its table is still to map).
    pub datasets: Vec<String>,
}

/// The page's state, but its location (the route adds it).
#[derive(Debug, Clone, Default, Serialize, ToSchema)]
pub struct Overview {
    /// `landing`, `lake` or `s3`.
    pub location: String,
    pub bucket: Option<String>,
    pub prefix: Option<String>,
    pub uploads: bool,
    /// A lake bucket: whether it is a data bucket (none: unknown or not a
    /// lake location).
    pub data_bucket: Option<bool>,
    /// A lake bucket: whether its layers are installed (its datasets may
    /// be published); none: unknown or not a lake location.
    pub layers: Option<bool>,
    /// A lake bucket: how far it is from taking the source's datasets
    /// (marked, install queued, catalogs made); none: not a lake location.
    pub layers_progress: Option<crate::layers_progress::LayersProgress>,
    pub last: Option<LastListing>,
    /// A lake bucket: whether the lake tells quality of its files as they
    /// arrive (`on`) or not yet (`pending`, `events_error` why); none:
    /// only listings read it (landing, external S3).
    pub events: Option<String>,
    pub events_error: Option<String>,
    pub files: Vec<OverviewFile>,
    pub sets: Vec<OverviewSet>,
    /// Current files no set takes, several take, whose structure changed,
    /// and not checked yet.
    pub unmatched: usize,
    pub several: usize,
    pub changed: usize,
    pub unchecked: usize,
}

type FileRow = (
    String,
    String,
    String,
    i64,
    String,
    DateTime<Utc>,
    Option<String>,
);

/// The files and sets of `source` (`mappings`: every dataset's, to name
/// who maps each set).
pub async fn of(
    pool: &PgPool,
    source: &str,
    mappings: &[crate::catalog::DatasetMapping],
) -> Result<Overview, sqlx::Error> {
    let sets = files_sets::sets(pool, source, None).await?;
    let checks = files_sets::checks(pool, source, None).await?;
    let rows: Vec<FileRow> = sqlx::query_as(
        "SELECT folder, name, sha256, size, state, landed_at, seen_by FROM quality.source_files
          WHERE source = $1 AND state IN ('current', 'gone')
          ORDER BY folder, name LIMIT 5000",
    )
    .bind(source)
    .fetch_all(pool)
    .await?;
    let mut out = assemble(source, &sets, &checks, rows, mappings);
    let read = header_reads(pool, source).await?;
    for f in &mut out.files {
        if let Some((m, c)) = read.get(&f.name) {
            f.metadata.clone_from(m);
            f.controls.clone_from(c);
        }
    }
    Ok(out)
}

type HeaderRead = (
    BTreeMap<String, String>,
    Vec<crate::files_cut_api::FileCheck>,
);

/// Each converted file's header metadata and control totals, by name, from
/// its newest conversion that has any.
async fn header_reads(
    pool: &PgPool,
    source: &str,
) -> Result<BTreeMap<String, HeaderRead>, sqlx::Error> {
    let rows: Vec<(String, Option<serde_json::Value>, Option<serde_json::Value>)> = sqlx::query_as(
        "SELECT DISTINCT ON (name) name, tally->'metadata', tally->'checks'
           FROM quality.file_conversions
          WHERE source = $1 AND (tally ? 'metadata' OR tally ? 'checks')
          ORDER BY name, converted_at DESC",
    )
    .bind(source)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(name, m, c)| {
            let m = m
                .and_then(|m| serde_json::from_value(m).ok())
                .unwrap_or_default();
            let c = c
                .and_then(|c| serde_json::from_value(c).ok())
                .unwrap_or_default();
            (name, (m, c))
        })
        .collect())
}

fn assemble(
    source: &str,
    sets: &[Set],
    checks: &BTreeMap<(String, String), Vec<Check>>,
    rows: Vec<FileRow>,
    mappings: &[crate::catalog::DatasetMapping],
) -> Overview {
    let name_of = |s: &Set| format!("{}.{}", s.series, s.part);
    let rules: Vec<_> = sets.iter().map(Set::rule).collect();
    let mut out = Overview::default();
    let mut counts: Vec<[usize; 6]> = vec![[0; 6]; sets.len()];
    for (folder, name, sha256, size, state, landed_at, seen_by) in rows {
        let takes = quality_files::sets::sets_of(&rules, &folder, &name);
        let mut verdicts = Vec::new();
        for &i in &takes {
            let s = &sets[i];
            let c = checks
                .get(&(s.series.clone(), s.part.clone()))
                .and_then(|c| c.iter().find(|c| c.name == name && c.sha256 == sha256));
            if state != "current" {
                continue;
            }
            counts[i][0] += 1;
            let slot = match c.map(|c| c.state.as_str()) {
                Some("matches") => 1,
                Some("changed") => 2,
                Some("accepted") => 3,
                Some("discarded") => 4,
                _ => 5,
            };
            counts[i][slot] += 1;
            if let Some(c) = c {
                verdicts.push(FileVerdict {
                    set: name_of(s),
                    check: c.clone(),
                });
            }
        }
        if state == "current" {
            out.unmatched += usize::from(takes.is_empty());
            out.several += usize::from(takes.len() > 1);
            out.changed += usize::from(verdicts.iter().any(|v| v.check.state == "changed"));
            out.unchecked += usize::from(verdicts.len() < takes.len());
        }
        out.files.push(OverviewFile {
            folder,
            name,
            size,
            state,
            landed_at,
            seen_by,
            sets: takes.iter().map(|&i| name_of(&sets[i])).collect(),
            checks: verdicts,
            metadata: BTreeMap::new(),
            controls: Vec::new(),
            masked: false,
        });
    }
    out.sets = sets
        .iter()
        .zip(counts)
        .map(
            |(s, [files, matches, changed, accepted, discarded, unchecked])| OverviewSet {
                series: s.series.clone(),
                part: s.part.clone(),
                folder: s.folder.clone(),
                pattern: s.pattern.clone(),
                on_change: s.on_change.clone(),
                on_arrival: s.on_arrival.clone(),
                version: s.versions.first().map_or(1, |v| v.0),
                versions: s.versions.len(),
                columns: crate::files_layouts::column_names(&s.table.names()),
                files,
                matches,
                changed,
                accepted,
                discarded,
                unchecked,
                datasets: crate::files_sets_ops::mapped_by(mappings, source, (&s.series, &s.part)),
            },
        )
        .collect();
    out
}

/// The sets proposed for the current files of `files` no set takes.
#[must_use]
pub fn proposal(o: &Overview) -> Vec<quality_files::sets::Proposed> {
    let free: Vec<(&str, &str)> = o
        .files
        .iter()
        .filter(|f| f.state == "current" && f.sets.is_empty())
        .filter(|f| crate::files::listed_verdict(&f.name).is_none())
        .map(|f| (f.folder.as_str(), f.name.as_str()))
        .collect();
    let taken: Vec<&str> = o.sets.iter().map(|s| s.series.as_str()).collect();
    quality_files::sets::propose(
        &free,
        &taken,
        |n| crate::files_layouts::suggest(n).series,
        |dir| {
            let mut s = crate::files_layouts::column_names(&[dir]).remove(0);
            if !s.starts_with(|c: char| c.is_ascii_lowercase()) {
                s = format!("s_{s}");
            }
            s.truncate(63);
            s
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(series: &str, pattern: &str) -> Set {
        let mut l = quality_files::detect(b"Id;Valor\n1;10\n").unwrap();
        l.confirm_all("a", "t");
        Set {
            series: series.into(),
            part: series.into(),
            folder: "files".into(),
            pattern: Some(pattern.into()),
            on_change: "skip".into(),
            on_arrival: "schedule".into(),
            table: l.clone(),
            versions: vec![(1, l, "f".into())],
        }
    }

    #[test]
    fn files_are_counted_by_the_sets_taking_them_and_their_verdicts() {
        let sets = [set("a", "a/*"), set("csv", "*.csv")];
        let check = |name: &str, state: &str| Check {
            name: name.into(),
            sha256: "x".into(),
            state: state.into(),
            version: Some(1),
            change: None,
            resolved_by: None,
            checker: String::new(),
        };
        let mut checks = BTreeMap::new();
        checks.insert(
            ("a".to_string(), "a".to_string()),
            vec![check("a/1.csv", "matches"), check("a/2.txt", "changed")],
        );
        let row = |n: &str| {
            (
                "files".into(),
                n.into(),
                "x".into(),
                1,
                "current".into(),
                Utc::now(),
                Some("event".into()),
            )
        };
        let o = assemble(
            "s",
            &sets,
            &checks,
            vec![row("a/1.csv"), row("a/2.txt"), row("b/3.txt")],
            &[],
        );
        assert_eq!(
            (o.unmatched, o.several, o.changed, o.unchecked),
            (1, 1, 1, 1)
        );
        assert_eq!(o.sets[0].files, 2);
        assert_eq!((o.sets[0].matches, o.sets[0].changed), (1, 1));
        assert_eq!(o.sets[1].unchecked, 1);
        let p = proposal(&o);
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].pattern, "b/*");
        assert_eq!(p[0].series, "b");
    }
}

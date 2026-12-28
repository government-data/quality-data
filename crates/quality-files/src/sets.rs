//! Sets of files (decision 0114, amendment of 2026-12-24): a person maps a
//! set — a folder or a name pattern — whose format is confirmed once; each
//! later file is checked against the set's format versions as soon as it
//! is listed or landed, and a file whose structure differs is held out
//! (never loaded silently) until someone accepts the change (a new version
//! of the format: older files keep reading with theirs) or discards it.
//!
//! Pure: a file's verdict against the versions ([`verdict`],
//! [`verdict_sheet`]), the version an accepted change makes ([`accepted`]),
//! the set's table as every version's columns ([`table_of`]) and the sets
//! proposed for the files no set takes yet ([`propose`]).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::layout::Layout;
use crate::matching::{check, Mismatch, Plan};
use crate::select::NamePattern;
use crate::sheet::{self, Sheet};

/// What changed in a file against its set's format, said with names only.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    /// A [`crate::LayoutCode`]'s code, or `file_new_columns` (named
    /// columns the format does not have) or `file_type_drift` (typed
    /// columns whose values mostly fail their type).
    pub code: String,
    /// For `layout_mismatch`: `encoding`, `separator` or `header`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
    /// The columns concerned (gone, reordered, new or drifting).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub columns: Vec<String>,
    /// Beside another change: the new columns the file also has.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub new_columns: Vec<String>,
    /// Beside another change: the columns whose values drift.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub drift: Vec<String>,
}

impl Change {
    /// Only values that fail their types: the structure is the format's,
    /// so accepting it reads the file under the same version.
    #[must_use]
    pub fn drift_only(&self) -> bool {
        self.code == DRIFT
    }

    /// One line for logs and the cut's failure: `code (item): columns`.
    #[must_use]
    pub fn line(&self) -> String {
        let mut out = self.code.clone();
        if let Some(i) = &self.item {
            out.push_str(&format!(" ({i})"));
        }
        if !self.columns.is_empty() {
            out.push_str(&format!(": {}", self.columns.join(", ")));
        }
        out
    }
}

/// The change code of new named columns.
pub const NEW_COLUMNS: &str = "file_new_columns";
/// The change code of values that mostly fail their column's type.
pub const DRIFT: &str = "file_type_drift";

/// A file against its set's format versions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Read exactly as `version` (the newest it matches).
    Matches { version: i32 },
    /// No version reads it as it is: the smallest change.
    Changed(Change),
}

fn of_mismatch(m: Mismatch) -> Change {
    Change {
        code: m.code.code().to_string(),
        item: m.item.map(str::to_owned),
        columns: m.columns,
        ..Change::default()
    }
}

fn of_plan(plan: Plan) -> Option<Change> {
    match (plan.new_columns.is_empty(), plan.drift.is_empty()) {
        (true, true) => None,
        (false, _) => Some(Change {
            code: NEW_COLUMNS.into(),
            columns: plan.new_columns,
            drift: plan.drift,
            ..Change::default()
        }),
        (true, false) => Some(Change {
            code: DRIFT.into(),
            columns: plan.drift,
            ..Change::default()
        }),
    }
}

fn judge<'a>(
    versions: &[(i32, &'a Layout)],
    mut one: impl FnMut(&'a Layout) -> Result<Plan, Mismatch>,
) -> Verdict {
    // The smallest change: a version reading the file with fewer new or
    // drifting columns beats a newer one, any such beats a mismatch (the
    // newest's), ties go to the newer.
    let rank = |c: &Change| match c.code.as_str() {
        NEW_COLUMNS | DRIFT => (0, c.columns.len()),
        _ => (1, 0),
    };
    let mut best: Option<Change> = None;
    for (version, layout) in versions {
        let change = match one(layout) {
            Ok(plan) => match of_plan(plan) {
                None => return Verdict::Matches { version: *version },
                Some(c) => c,
            },
            Err(m) => of_mismatch(m),
        };
        if best.as_ref().is_none_or(|b| rank(&change) < rank(b)) {
            best = Some(change);
        }
    }
    Verdict::Changed(best.unwrap_or_else(|| Change {
        code: crate::LayoutCode::LayoutMismatch.code().into(),
        ..Change::default()
    }))
}

/// A text file's first bytes against the set's versions, newest first:
/// the newest version that reads it exactly (no new column, no drift), or
/// the smallest change (fewest new columns; else what differs from the
/// newest).
#[must_use]
pub fn verdict(versions: &[(i32, &Layout)], sample: &[u8]) -> Verdict {
    judge(versions, |l| {
        if l.sheet().is_some() {
            return Err(Mismatch::of(crate::LayoutCode::FileUnreadable));
        }
        check(l, sample)
    })
}

/// A workbook against the set's versions, newest first; `read` opens a
/// version's sheet (`None`: the workbook has no sheet of that name).
pub fn verdict_sheet<'a>(
    versions: &[(i32, &'a Layout)],
    mut read: impl FnMut(&str) -> Option<&'a Sheet>,
) -> Verdict {
    judge(versions, |l| {
        let sheets = l.sheets();
        let Some((first, also)) = sheets.split_first() else {
            return Err(Mismatch::of(crate::LayoutCode::FileUnreadable));
        };
        // The sheets it also reads must be there and read as the first.
        for name in also {
            let mut plan = sheet::check(l, read(name))?;
            plan.new_columns.clear();
            plan.drift.clear();
        }
        sheet::check(l, read(first))
    })
}

/// The version an accepted change makes: the file's own format and
/// columns as `found` reads them, each column the newest version names
/// keeping its confirmed type (the set's table keeps one type per column).
#[must_use]
pub fn accepted(newest: &Layout, found: &Layout) -> Layout {
    let kept: BTreeMap<&str, _> = newest
        .field_columns()
        .map(|c| (c.name.as_str(), c))
        .collect();
    let mut out = found.clone();
    for c in &mut out.columns {
        if let Some(k) = kept.get(c.name.as_str()) {
            // Its type and steps as the newest version confirmed them.
            *c = (*k).clone();
        }
    }
    // The columns the newest version makes (a constant, the sheet, the
    // file's date, a composition) and its control totals stay.
    out.columns
        .extend(newest.columns.iter().filter(|c| !c.is_field()).cloned());
    out.checks = newest.checks.clone();
    if let (
        crate::layout::Format::Sheet { also: keep, .. },
        crate::layout::Format::Sheet { also, .. },
    ) = (&newest.format, &mut out.format)
    {
        also.clone_from(keep);
    }
    out
}

/// The set's table once `version` is accepted: every column it had, then
/// the version's new ones, its read items the version's.
#[must_use]
pub fn table_of(table: &Layout, version: &Layout) -> Layout {
    let mut out = version.clone();
    let mut columns = table.columns.clone();
    for c in &version.columns {
        if !columns.iter().any(|t| t.name == c.name) {
            columns.push(c.clone());
        }
    }
    out.columns = columns;
    out
}

/// A set as a rule takes files: its folder and name pattern (none: every
/// file of the folder).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule<'a> {
    pub folder: &'a str,
    pub pattern: Option<&'a str>,
}

impl Rule<'_> {
    /// Whether the rule takes `name` in `folder`.
    #[must_use]
    pub fn takes(&self, folder: &str, name: &str) -> bool {
        if folder != self.folder {
            return false;
        }
        match self.pattern.filter(|p| !p.trim().is_empty()) {
            None => true,
            Some(p) => NamePattern::parse(p).is_some_and(|p| p.read(name).is_some()),
        }
    }
}

/// The sets (by index) that take `name` in `folder`: none, one, or several
/// (each would read it: the page says so).
#[must_use]
pub fn sets_of(rules: &[Rule<'_>], folder: &str, name: &str) -> Vec<usize> {
    rules
        .iter()
        .enumerate()
        .filter(|(_, r)| r.takes(folder, name))
        .map(|(i, _)| i)
        .collect()
}

/// A set proposed for files no set takes: its rule and a sample file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Proposed {
    /// A plain name for it (its schema and table in the explorer).
    pub series: String,
    pub folder: String,
    pub pattern: String,
    /// The files it takes, by name.
    pub files: Vec<String>,
    /// The file its format is detected on: the newest name.
    pub sample: String,
}

fn common_prefix<'a>(a: &'a str, b: &str) -> &'a str {
    let end = a
        .char_indices()
        .zip(b.chars())
        .find(|((_, x), y)| x != y)
        .map_or(a.len().min(b.len()), |((i, _), _)| i);
    &a[..end.min(a.len())]
}

fn common_suffix<'a>(a: &'a str, b: &str) -> &'a str {
    let n = a
        .chars()
        .rev()
        .zip(b.chars().rev())
        .take_while(|(x, y)| x == y)
        .map(|(x, _)| x.len_utf8())
        .sum::<usize>();
    &a[a.len() - n..]
}

/// A pattern taking every name of `names` (a sub-folder's files: its
/// folder then `*`): the names' common start and end around one `*`, or
/// the name itself when there is one.
fn pattern_of(names: &[&str]) -> String {
    let (first, rest) = names.split_first().expect("a group has a file");
    if rest.is_empty() {
        return (*first).to_string();
    }
    let mut start = *first;
    let mut end = *first;
    for n in rest {
        start = common_prefix(start, n);
        end = common_suffix(end, n);
    }
    // The end begins after the start's last character.
    let end = if start.len() + end.len() > first.len() {
        &end[start.len() + end.len() - first.len()..]
    } else {
        end
    };
    // A date or a number half shared is part of what varies.
    let start = start.trim_end_matches(|c: char| c.is_ascii_digit() || c == '-');
    let end = end.trim_start_matches(|c: char| c.is_ascii_digit() || c == '-');
    format!("{}*{}", start.replace('*', ""), end.replace('*', ""))
}

/// Proposes sets for the files no set takes (`files`: folder and name,
/// newest last): one per sub-folder holding no sub-folder (its rule
/// `sub/folder/*`), and the files right in another folder grouped by the series their names suggest
/// (`suggest`: a name's series); a sub-folder's set is named by its last
/// folder (`plain`: a name made a plain one). Names already taken by
/// `taken` (sets saved) get a number.
pub fn propose(
    files: &[(&str, &str)],
    taken: &[&str],
    suggest: impl Fn(&str) -> String,
    plain: impl Fn(&str) -> String,
) -> Vec<Proposed> {
    let mut groups: BTreeMap<(String, String), Vec<&str>> = BTreeMap::new();
    // A folder holding sub-folders too: its own files go by name (a
    // `dir/*` set would take the sub-folders' files as well).
    let parent = |folder: &str, dir: &str| {
        files.iter().any(|(f, n)| {
            *f == folder
                && n.rsplit_once('/')
                    .is_some_and(|(d, _)| d.len() > dir.len() && d.starts_with(&format!("{dir}/")))
        })
    };
    for (folder, name) in files {
        let key = match name.rsplit_once('/') {
            Some((dir, base)) if parent(folder, dir) => format!("s:{}", suggest(base)),
            Some((dir, _)) => format!("d:{dir}"),
            None => format!("s:{}", suggest(name)),
        };
        let key = match name.rsplit_once('/') {
            Some((dir, _)) if key.starts_with("s:") => format!("{key}\u{0}{dir}"),
            _ => key,
        };
        groups
            .entry(((*folder).to_string(), key))
            .or_default()
            .push(name);
    }
    let mut used: Vec<String> = taken.iter().map(|s| (*s).to_string()).collect();
    let mut out = Vec::new();
    for ((folder, key), names) in groups {
        let (pattern, base) = match key.strip_prefix("d:") {
            Some(dir) => (
                format!("{dir}/*"),
                plain(dir.rsplit('/').next().unwrap_or(dir)),
            ),
            None => (
                pattern_of(&names),
                key[2..]
                    .split('\u{0}')
                    .next()
                    .unwrap_or_default()
                    .to_string(),
            ),
        };
        let mut series = base.clone();
        let mut k = 2;
        while used.contains(&series) {
            let tail = format!("_{k}");
            let mut b = base.clone();
            b.truncate(63 - tail.len());
            series = format!("{b}{tail}");
            k += 1;
        }
        used.push(series.clone());
        out.push(Proposed {
            series,
            folder,
            pattern,
            sample: (*names.last().expect("a group has a file")).to_string(),
            files: names.iter().map(|n| (*n).to_string()).collect(),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::detect;

    fn layout(text: &str) -> Layout {
        let mut l = detect(text.as_bytes()).unwrap();
        l.confirm_all("a", "t");
        l
    }

    const BASE: &str = "Id;Nombre;Valor\n1;Ana;10\n2;Luis;20\n3;Eva;30\n";

    #[test]
    fn a_file_as_its_format_matches_the_newest_version_that_reads_it() {
        let v1 = layout(BASE);
        let v2 = layout("Id;Nombre;Valor;Zona\n1;Ana;10;N\n2;Luis;20;S\n3;Eva;30;E\n");
        assert_eq!(
            verdict(&[(2, &v2), (1, &v1)], BASE.as_bytes()),
            Verdict::Matches { version: 1 }
        );
        assert_eq!(
            verdict(&[(1, &v1)], BASE.as_bytes()),
            Verdict::Matches { version: 1 }
        );
    }

    #[test]
    fn a_changed_file_names_its_smallest_change_across_the_versions() {
        let v1 = layout(BASE);
        // v2 accepted a file without Valor; a file with Valor and Zona is v1
        // plus Zona, not v2 plus Valor and Zona.
        let v2 = layout("Id;Nombre\n1;Ana\n2;Luis\n3;Eva\n");
        let both = "Id;Nombre;Valor;Zona\n1;Ana;10;N\n2;Luis;20;S\n3;Eva;30;E\n";
        let Verdict::Changed(c) = verdict(&[(2, &v2), (1, &v1)], both.as_bytes()) else {
            panic!("a new column is a change");
        };
        assert_eq!(
            (c.code.as_str(), c.columns.clone()),
            (NEW_COLUMNS, vec!["Zona".into()])
        );
        // A file no version reads says what differs from the newest.
        let comma = "Id,Nombre\n1,Ana\n2,Luis\n";
        let Verdict::Changed(c) = verdict(&[(2, &v2), (1, &v1)], comma.as_bytes()) else {
            panic!("another separator is a change");
        };
        assert_eq!(c.item.as_deref(), Some("separator"));
    }

    #[test]
    fn a_new_column_a_gone_one_a_separator_or_drift_is_a_change() {
        let v1 = layout(BASE);
        let added = "Id;Nombre;Valor;Zona\n1;Ana;10;N\n2;Luis;20;S\n";
        let Verdict::Changed(c) = verdict(&[(1, &v1)], added.as_bytes()) else {
            panic!("a new column is a change");
        };
        assert_eq!(
            (c.code.as_str(), c.columns.clone()),
            (NEW_COLUMNS, vec!["Zona".into()])
        );
        let gone = "Id;Valor\n1;10\n2;20\n";
        let Verdict::Changed(c) = verdict(&[(1, &v1)], gone.as_bytes()) else {
            panic!("a gone column is a change");
        };
        assert_eq!(c.code, "source_column_gone");
        assert_eq!(c.columns, vec!["Nombre".to_string()]);
        let comma = "Id,Nombre,Valor\n1,Ana,10\n2,Luis,20\n";
        let Verdict::Changed(c) = verdict(&[(1, &v1)], comma.as_bytes()) else {
            panic!("another separator is a change");
        };
        assert_eq!(
            (c.code.as_str(), c.item.as_deref()),
            ("layout_mismatch", Some("separator"))
        );
        let moved = "Nombre;Id;Valor\nAna;1;10\nLuis;2;20\n";
        let Verdict::Changed(c) = verdict(&[(1, &v1)], moved.as_bytes()) else {
            panic!("a reordered file is a change");
        };
        assert_eq!(c.code, "file_columns_reordered");
        let drift = "Id;Nombre;Valor\n1;Ana;x\n2;Luis;y\n3;Eva;z\n";
        let Verdict::Changed(c) = verdict(&[(1, &v1)], drift.as_bytes()) else {
            panic!("drift is a change");
        };
        assert!(c.drift_only());
        assert_eq!(c.columns, vec!["Valor".to_string()]);
        assert_eq!(c.line(), "file_type_drift: Valor");
    }

    #[test]
    fn an_accepted_change_keeps_the_known_types_and_the_table_every_column() {
        let v1 = layout(BASE);
        let found = detect(b"Nombre;Id;Valor;Zona\nAna;1;10;N\nLuis;2;20;S\n").unwrap();
        let v2 = accepted(&v1, &found);
        assert_eq!(v2.names(), ["Nombre", "Id", "Valor", "Zona"]);
        let id = |l: &Layout| {
            l.columns
                .iter()
                .find(|c| c.name == "Id")
                .unwrap()
                .ty
                .clone()
        };
        assert_eq!(id(&v2), id(&v1));
        let moved = "Nombre;Id;Valor;Zona\nAna;1;10;N\nLuis;2;20;S\n";
        assert_eq!(
            verdict(&[(2, &v2), (1, &v1)], moved.as_bytes()),
            Verdict::Matches { version: 2 }
        );
        assert_eq!(
            verdict(&[(2, &v2), (1, &v1)], BASE.as_bytes()),
            Verdict::Matches { version: 1 }
        );
        let gone = accepted(&v1, &detect(b"Id;Valor\n1;10\n2;20\n").unwrap());
        let table = table_of(&table_of(&v1, &v2), &gone);
        assert_eq!(table.names(), ["Id", "Nombre", "Valor", "Zona"]);
    }

    #[test]
    fn a_rule_takes_its_folder_and_pattern_and_a_file_may_fall_in_none_or_two() {
        let rules = [
            Rule {
                folder: "files",
                pattern: Some("ventas/*"),
            },
            Rule {
                folder: "files",
                pattern: Some("*.csv"),
            },
            Rule {
                folder: "entregas",
                pattern: None,
            },
        ];
        assert_eq!(sets_of(&rules, "files", "ventas/a.csv"), vec![0, 1]);
        assert_eq!(sets_of(&rules, "files", "otros/a.txt"), Vec::<usize>::new());
        assert_eq!(sets_of(&rules, "entregas", "x.txt"), vec![2]);
    }

    #[test]
    fn sets_are_proposed_by_sub_folder_then_by_suggested_series() {
        let files = [
            ("files", "qd/clientes/c_2026-12-01.csv"),
            ("files", "qd/clientes/c_2026-12-02.csv"),
            ("files", "qd/ventas/v.txt"),
            ("files", "qd/zonas_1.csv"),
            ("files", "qd/zonas_2.csv"),
            ("files", "maestro_20261201.csv"),
            ("files", "maestro_20261202.csv"),
            ("files", "otro.csv"),
        ];
        let suggest = |n: &str| {
            let stem = n
                .rsplit('/')
                .next()
                .unwrap()
                .split(['_', '.'])
                .next()
                .unwrap();
            let dirs = n.rsplit_once('/').map(|(d, _)| d.replace('/', "_"));
            match dirs {
                Some(d) => format!("{d}_{stem}"),
                None => stem.to_string(),
            }
        };
        let p = propose(&files, &["otro"], suggest, str::to_owned);
        let by: Vec<(&str, &str, usize)> = p
            .iter()
            .map(|s| (s.series.as_str(), s.pattern.as_str(), s.files.len()))
            .collect();
        assert_eq!(
            by,
            [
                ("clientes", "qd/clientes/*", 2),
                ("ventas", "qd/ventas/*", 1),
                ("maestro", "maestro_*.csv", 2),
                ("otro_2", "otro.csv", 1),
                ("zonas", "qd/zonas_*.csv", 2),
            ]
        );
        assert_eq!(p[0].sample, "qd/clientes/c_2026-12-02.csv");
    }

    #[test]
    fn a_pattern_of_names_keeps_their_common_ends() {
        assert_eq!(pattern_of(&["a.csv"]), "a.csv");
        assert_eq!(pattern_of(&["ab1.csv", "ab2.csv"]), "ab*.csv");
        assert_eq!(pattern_of(&["aa", "aaa"]), "aa*");
    }
}

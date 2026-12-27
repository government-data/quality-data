//! Exporting the installation's edits back to the entity's configuration
//! (decision 0111, point 6), the pure part: which files of a dataset that
//! came from the applied configuration release changed on `main`, the
//! paths they have in the entity's repository, a unified diff of each
//! (`changes.patch`, `git apply`-able from the repository's root) and the
//! `.zip` that carries them. No data and no secret reach any of it: the
//! same text the catalog holds.

use sha2::{Digest, Sha256};

/// A dataset's files as the catalog keeps them: its mapping and its rules
/// files `(file, yaml)`.
pub type Files = (String, Vec<(String, String)>);

/// One file of a dataset changed on `main` since the applied release.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct FileChange {
    /// `mapping`, or the rules file's name.
    pub file: String,
    /// Its path in the entity's repository.
    pub path: String,
    /// `added`, `changed` or `removed` on `main`.
    pub change: &'static str,
    /// Its text before (the release's) and now (`main`'s).
    #[serde(skip)]
    pub before: Option<String>,
    #[serde(skip)]
    pub after: Option<String>,
}

/// The path of a dataset's file in the entity's repository.
pub fn repo_path(dataset: &str, file: &str) -> String {
    if file == "mapping" {
        format!("catalog/datasets/{dataset}.yaml")
    } else {
        format!("catalog/rules/{dataset}/{file}")
    }
}

/// A file's text in `files`.
pub fn text_of<'a>(files: &'a Files, file: &str) -> Option<&'a str> {
    if file == "mapping" {
        return Some(files.0.as_str());
    }
    files
        .1
        .iter()
        .find(|(f, _)| f == file)
        .map(|(_, y)| y.as_str())
}

/// What changed from the release's files (`base`) to `main`'s, by file:
/// the mapping first, then the rules files by name. Empty when the
/// dataset did not come from the release (no `base`).
pub fn changed(dataset: &str, base: Option<&Files>, main: Option<&Files>) -> Vec<FileChange> {
    let Some(base) = base else {
        return Vec::new();
    };
    let mut names: Vec<String> = vec!["mapping".into()];
    let mut rules: Vec<&str> = base.1.iter().map(|(f, _)| f.as_str()).collect();
    if let Some(m) = main {
        rules.extend(m.1.iter().map(|(f, _)| f.as_str()));
    }
    rules.sort_unstable();
    rules.dedup();
    names.extend(rules.into_iter().map(str::to_string));
    names
        .into_iter()
        .filter_map(|file| {
            let before = text_of(base, &file).map(str::to_string);
            let mut after = main.and_then(|m| text_of(m, &file)).map(str::to_string);
            // A rules file exported goes formatted (decision 0117); one
            // `main` did not change is not exported.
            if file != "mapping" && before != after {
                after = after.map(|a| crate::rules_format::formatted(&a));
            }
            let change = match (&before, &after) {
                (Some(b), Some(a)) if b == a => return None,
                (None, None) => return None,
                (None, Some(_)) => "added",
                (Some(_), None) => "removed",
                (Some(_), Some(_)) => "changed",
            };
            Some(FileChange {
                path: repo_path(dataset, &file),
                file,
                change,
                before,
                after,
            })
        })
        .collect()
}

/// The path of a source's file in the entity's repository.
pub fn source_path(source: &str) -> String {
    format!("catalog/sources/{source}.yaml")
}

/// Whether `line` starts a top-level key or ends the document's mapping:
/// text at its first column (a comment there too).
fn top_level(line: &str) -> bool {
    line.chars().next().is_some_and(|c| !c.is_whitespace())
}

/// A source's file `yaml` (as the release carried it) with its top-level
/// `monitoring:` section replaced by `section` (the catalog's document,
/// `monitoring:` and its lines), or taken out when `None`; added at the
/// end when the file had none. Every other line is kept as it was.
pub fn with_monitoring(yaml: &str, section: Option<&str>) -> String {
    let lines = lines(yaml);
    let start = lines
        .iter()
        .position(|l| l.starts_with("monitoring:") || l.starts_with("monitoring :"));
    let section = section.map(|s| {
        let mut s = s.to_string();
        if !s.ends_with('\n') {
            s.push('\n');
        }
        s
    });
    let Some(start) = start else {
        let mut out = yaml.to_string();
        if let Some(s) = section {
            if !out.is_empty() && !out.ends_with('\n') {
                out.push('\n');
            }
            out.push_str(&s);
        }
        return out;
    };
    // The section's lines: up to the next top-level line, blank lines at
    // its end left to what follows.
    let mut end = start + 1;
    while end < lines.len() && !top_level(lines[end]) {
        end += 1;
    }
    while end > start + 1 && lines[end - 1].trim().is_empty() {
        end -= 1;
    }
    let mut out: String = lines[..start].concat();
    if let Some(s) = section {
        out.push_str(&s);
    }
    out.push_str(&lines[end..].concat());
    out
}

/// The top-level `monitoring:` section of a source's document (its lines,
/// blank lines at its end left out), `None` without one.
pub fn monitoring_of(doc: Option<&str>) -> Option<String> {
    let lines = lines(doc?);
    let start = lines
        .iter()
        .position(|l| l.starts_with("monitoring:") || l.starts_with("monitoring :"))?;
    let mut end = start + 1;
    while end < lines.len() && !top_level(lines[end]) {
        end += 1;
    }
    while end > start + 1 && lines[end - 1].trim().is_empty() {
        end -= 1;
    }
    Some(lines[start..end].concat())
}

/// A source whose document changed on `main` (`main`) since the release
/// (`base`, both as the catalog keeps them), as its repository file: the
/// release's text (`release`) with what changed written again, its
/// `monitoring:` (decision 0115) and its `dashboard:` line (decision
/// 0116), each only when it changed. `None` when nothing changed, or when
/// the release's text is not known (a release received before it was
/// kept).
pub fn source_change(
    source: &str,
    release: Option<&str>,
    base: Option<&str>,
    main: Option<&str>,
) -> Option<FileChange> {
    if base == main {
        return None;
    }
    let before = release?;
    let mut after = before.to_string();
    let section = monitoring_of(main);
    if monitoring_of(base) != section {
        after = with_monitoring(&after, section.as_deref());
    }
    let chosen = crate::source_dashboard::chosen(main);
    if crate::source_dashboard::chosen(base) != chosen {
        after = crate::source_dashboard::with_chosen(&after, &chosen);
    }
    if after == before {
        return None;
    }
    Some(FileChange {
        file: "source".into(),
        path: source_path(source),
        change: "changed",
        before: Some(before.to_string()),
        after: Some(after),
    })
}

/// A text's SHA-256, hex.
pub fn sha256(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

/// The lines of `text`, each with its end of line.
fn lines(text: &str) -> Vec<&str> {
    text.split_inclusive('\n').collect()
}

/// Past this many cells the diff does not look for common lines: the file
/// is given whole as removed and added (still `git apply`-able).
const MAX_CELLS: usize = 16_000_000;
/// Lines of context around each hunk, as `git diff`.
const CONTEXT: usize = 3;

/// The edit script from `a` to `b`: `(' ' | '-' | '+', line)`.
fn script<'a>(a: &[&'a str], b: &[&'a str]) -> Vec<(char, &'a str)> {
    let (n, m) = (a.len(), b.len());
    if n.saturating_mul(m) > MAX_CELLS {
        let mut out: Vec<(char, &str)> = a.iter().map(|l| ('-', *l)).collect();
        out.extend(b.iter().map(|l| ('+', *l)));
        return out;
    }
    // Longest common subsequence from the ends.
    let mut lcs = vec![0u32; (n + 1) * (m + 1)];
    let at = |i: usize, j: usize| i * (m + 1) + j;
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            lcs[at(i, j)] = if a[i] == b[j] {
                lcs[at(i + 1, j + 1)] + 1
            } else {
                lcs[at(i + 1, j)].max(lcs[at(i, j + 1)])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut out = Vec::with_capacity(n.max(m));
    while i < n || j < m {
        if i < n && j < m && a[i] == b[j] {
            out.push((' ', a[i]));
            i += 1;
            j += 1;
        } else if i < n && (j == m || lcs[at(i + 1, j)] >= lcs[at(i, j + 1)]) {
            out.push(('-', a[i]));
            i += 1;
        } else {
            out.push(('+', b[j]));
            j += 1;
        }
    }
    out
}

/// A line as a patch writes it: a missing end of line marked as git does.
fn patch_line(out: &mut String, sign: char, line: &str) {
    out.push(sign);
    out.push_str(line);
    if !line.ends_with('\n') {
        out.push_str("\n\\ No newline at end of file\n");
    }
}

/// The hunks of `script`, with CONTEXT lines around each change.
fn hunks(script: &[(char, &str)]) -> String {
    let changes: Vec<usize> = (0..script.len()).filter(|&k| script[k].0 != ' ').collect();
    let mut out = String::new();
    let mut k = 0;
    while k < changes.len() {
        let start = changes[k].saturating_sub(CONTEXT);
        let mut end = (changes[k] + CONTEXT + 1).min(script.len());
        while k + 1 < changes.len() && changes[k + 1] <= end + CONTEXT {
            k += 1;
            end = (changes[k] + CONTEXT + 1).min(script.len());
        }
        k += 1;
        let old_at = script[..start].iter().filter(|(s, _)| *s != '+').count();
        let new_at = script[..start].iter().filter(|(s, _)| *s != '-').count();
        let old_len = script[start..end].iter().filter(|(s, _)| *s != '+').count();
        let new_len = script[start..end].iter().filter(|(s, _)| *s != '-').count();
        let first = |at: usize, len: usize| if len == 0 { at } else { at + 1 };
        out.push_str(&format!(
            "@@ -{},{old_len} +{},{new_len} @@\n",
            first(old_at, old_len),
            first(new_at, new_len)
        ));
        for (sign, line) in &script[start..end] {
            patch_line(&mut out, *sign, line);
        }
    }
    out
}

/// A file's unified diff from `before` to `after` (`None`: absent), as
/// `git diff` writes it, with the repository path on both sides.
pub fn unified_diff(path: &str, before: Option<&str>, after: Option<&str>) -> String {
    let a = lines(before.unwrap_or(""));
    let b = lines(after.unwrap_or(""));
    let mut out = format!("diff --git a/{path} b/{path}\n");
    match (before, after) {
        (None, Some(_)) => out.push_str("new file mode 100644\n--- /dev/null\n"),
        (Some(_), None) => out.push_str(&format!("deleted file mode 100644\n--- a/{path}\n")),
        _ => out.push_str(&format!("--- a/{path}\n")),
    }
    if after.is_some() {
        out.push_str(&format!("+++ b/{path}\n"));
    } else {
        out.push_str("+++ /dev/null\n");
    }
    out.push_str(&hunks(&script(&a, &b)));
    out
}

/// CRC-32 (IEEE), as a zip entry carries it.
fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// A `.zip` of `entries` `(path, bytes)`, stored (no compression: a few
/// YAML files), every entry dated 1980-01-01 so the same files give the
/// same bytes.
pub fn zip(entries: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    let u16le = |v: &mut Vec<u8>, n: u16| v.extend_from_slice(&n.to_le_bytes());
    let u32le = |v: &mut Vec<u8>, n: u32| v.extend_from_slice(&n.to_le_bytes());
    for (path, bytes) in entries {
        let offset = out.len() as u32;
        let (crc, size, name) = (crc32(bytes), bytes.len() as u32, path.as_bytes());
        // Local header: version 2.0, UTF-8 names (bit 11), stored, DOS date 1980-01-01.
        u32le(&mut out, 0x0403_4b50);
        for n in [20u16, 0x0800, 0, 0, 0x0021] {
            u16le(&mut out, n);
        }
        for n in [crc, size, size] {
            u32le(&mut out, n);
        }
        u16le(&mut out, name.len() as u16);
        u16le(&mut out, 0);
        out.extend_from_slice(name);
        out.extend_from_slice(bytes);
        u32le(&mut central, 0x0201_4b50);
        for n in [20u16, 20, 0x0800, 0, 0, 0x0021] {
            u16le(&mut central, n);
        }
        for n in [crc, size, size] {
            u32le(&mut central, n);
        }
        for n in [name.len() as u16, 0, 0, 0, 0] {
            u16le(&mut central, n);
        }
        u32le(&mut central, 0o100_644 << 16);
        u32le(&mut central, offset);
        central.extend_from_slice(name);
    }
    let (at, len, count) = (out.len() as u32, central.len() as u32, entries.len() as u16);
    out.extend_from_slice(&central);
    u32le(&mut out, 0x0605_4b50);
    for n in [0u16, 0, count, count] {
        u16le(&mut out, n);
    }
    u32le(&mut out, len);
    u32le(&mut out, at);
    u16le(&mut out, 0);
    out
}

#[cfg(test)]
mod tests;

//! Line-level YAML editing: blocks found by their key and indentation,
//! replaced, removed or extended without touching the lines around them
//! (comments and style kept). Only the block shapes the catalog's files
//! use are handled: `key:` with a scalar or flow value on its line, or
//! with an indented block under it.

use std::ops::Range;

/// A line's indentation, in spaces.
pub(crate) fn indent(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

/// Whether a line holds nothing but whitespace or a comment.
pub(crate) fn idle(line: &str) -> bool {
    let t = line.trim();
    t.is_empty() || t.starts_with('#')
}

/// The key a line opens at its indentation (`  Name: {…}` → `Name`),
/// quotes taken off; a list item (`- …`) opens none.
pub(crate) fn key_of(line: &str) -> Option<&str> {
    let t = line.trim_start();
    if t.starts_with('-') || t.starts_with('#') {
        return None;
    }
    let (key, _) = t.split_once(':')?;
    Some(key.trim().trim_matches('"').trim_matches('\''))
}

/// What follows `key:` on its line, trimmed.
pub(crate) fn value_of(line: &str) -> &str {
    line.split_once(':').map_or("", |(_, v)| v.trim())
}

/// The lines of the entry that `start` opens: it and every following line
/// more indented than it (idle lines inside count; trailing idle ones do
/// not).
pub(crate) fn entry(lines: &[String], start: usize) -> Range<usize> {
    let base = indent(&lines[start]);
    let mut end = start + 1;
    for (i, line) in lines.iter().enumerate().skip(start + 1) {
        if idle(line) {
            continue;
        }
        if indent(line) <= base {
            break;
        }
        end = i + 1;
    }
    start..end
}

/// The line that opens `key` at exactly `at` spaces within `within`.
pub(crate) fn find_key(
    lines: &[String],
    within: Range<usize>,
    at: usize,
    key: &str,
) -> Option<usize> {
    within
        .into_iter()
        .find(|&i| !idle(&lines[i]) && indent(&lines[i]) == at && key_of(&lines[i]) == Some(key))
}

/// The indentation of the first meaningful line inside an entry, or
/// `fallback` when it has none.
pub(crate) fn child_indent(lines: &[String], entry: &Range<usize>, fallback: usize) -> usize {
    lines[entry.start + 1..entry.end]
        .iter()
        .find(|l| !idle(l))
        .map_or(fallback, |l| indent(l))
}

/// A file's lines, owned.
pub(crate) fn lines(text: &str) -> Vec<String> {
    text.lines().map(str::to_string).collect()
}

/// Lines back into a file, ending with one newline.
pub(crate) fn join(lines: &[String]) -> String {
    let mut text = lines.join("\n");
    while text.ends_with("\n\n") {
        text.pop();
    }
    text + "\n"
}

/// A YAML string, double-quoted.
pub(crate) fn quoted(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_default()
}

/// A plain scalar unquoted, a quoted one unquoted.
pub(crate) fn unquoted(text: &str) -> String {
    let t = text.trim();
    if t.starts_with('"') {
        serde_json::from_str(t).unwrap_or_else(|_| t.trim_matches('"').to_string())
    } else {
        t.trim_matches('\'').to_string()
    }
}

/// The items of a one-line flow list (`[A, B]`), or `None` when the value
/// is not one.
pub(crate) fn flow_items(value: &str) -> Option<Vec<String>> {
    let inner = value.trim().strip_prefix('[')?.strip_suffix(']')?;
    Some(
        inner
            .split(',')
            .map(unquoted)
            .filter(|s| !s.is_empty())
            .collect(),
    )
}

/// A flow list wrapped as `sfc_matrix.py` writes it: `[A, B, …` on the
/// key's line, continued at `indent + 2` before `width` characters.
pub(crate) fn wrapped_list(
    key_indent: usize,
    key: &str,
    items: &[String],
    width: usize,
) -> Vec<String> {
    let head = format!("{}{key}: [", " ".repeat(key_indent));
    let more = " ".repeat(key_indent + 2);
    let mut out = vec![head];
    for (n, item) in items.iter().enumerate() {
        let piece = if n + 1 == items.len() {
            format!("{item}]")
        } else {
            format!("{item}, ")
        };
        let last = out.last_mut().expect("a line");
        if last.trim_end().len() + piece.trim_end().len() > width && !last.ends_with('[') {
            let trimmed = last.trim_end().to_string();
            *last = trimmed;
            out.push(format!("{more}{piece}"));
        } else {
            last.push_str(&piece);
        }
    }
    if items.is_empty() {
        out[0].push(']');
    }
    out
}

/// Every item of a list continued over lines: the value of `key` from its
/// line to the closing `]`; the lines it spans.
pub(crate) fn spanned_list(lines: &[String], at: usize) -> Option<(Vec<String>, Range<usize>)> {
    let mut text = value_of(&lines[at]).to_string();
    let mut end = at + 1;
    if text.is_empty() {
        // `key:` then `[A, B,` on the next lines.
        let next = (at + 1..lines.len()).find(|&i| !idle(&lines[i]))?;
        text = lines[next].trim().to_string();
        end = next + 1;
    }
    if !text.starts_with('[') {
        return None;
    }
    while !text.trim_end().ends_with(']') {
        let line = lines.get(end)?;
        text.push(' ');
        text.push_str(line.trim());
        end += 1;
    }
    Some((flow_items(&text)?, at..end))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_end_where_the_indentation_does() {
        let l = lines("a:\n  b: 1\n\n  # c\n  d:\n    e: 2\nf: 3\n");
        assert_eq!(entry(&l, 0), 0..6);
        assert_eq!(entry(&l, 4), 4..6);
        assert_eq!(find_key(&l, 0..6, 2, "d"), Some(4));
    }

    #[test]
    fn lists_wrap_and_read_back() {
        let items: Vec<String> = (0..12).map(|i| format!("Field{i}")).collect();
        let w = wrapped_list(4, "fields", &items, 40);
        assert!(w.len() > 1 && w.iter().all(|l| l.len() <= 40));
        let (back, span) = spanned_list(&w, 0).unwrap();
        assert_eq!((back, span), (items, 0..w.len()));
        assert_eq!(wrapped_list(2, "x", &[], 80), ["  x: []"]);
        assert_eq!(flow_items(r#"[A, "B c"]"#).unwrap(), ["A", "B c"]);
    }
}

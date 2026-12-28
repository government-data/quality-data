//! A rules file's `rules:` list edited as text: items appended, an item
//! removed or its severity set, found by its `id`. The rest of the file
//! (comments, other rules, their style) stays as written.

use std::ops::Range;

use crate::text::{entry, idle, indent, join, key_of, lines, unquoted, value_of};

/// The `rules:` line and its block.
fn rules_block(lines: &[String]) -> Option<(usize, Range<usize>)> {
    let at =
        (0..lines.len()).find(|&i| indent(&lines[i]) == 0 && key_of(&lines[i]) == Some("rules"))?;
    Some((at, entry(lines, at)))
}

/// Each item of the list: from its `- ` line to the next one's.
fn items(lines: &[String], block: &Range<usize>) -> Vec<Range<usize>> {
    let starts: Vec<usize> = (block.start + 1..block.end)
        .filter(|&i| lines[i].trim_start().starts_with("- ") || lines[i].trim() == "-")
        .collect();
    let Some(&first) = starts.first() else {
        return Vec::new();
    };
    let dash = indent(&lines[first]);
    let starts: Vec<usize> = starts
        .into_iter()
        .filter(|&i| indent(&lines[i]) == dash)
        .collect();
    starts
        .iter()
        .enumerate()
        .map(|(n, &s)| {
            let end = starts.get(n + 1).copied().unwrap_or(block.end);
            // Trailing idle lines belong to what follows.
            let end = (s + 1..end)
                .rev()
                .find(|&i| !idle(&lines[i]))
                .map_or(s + 1, |i| i + 1);
            s..end
        })
        .collect()
}

/// An item's `id`.
fn item_id(lines: &[String], item: &Range<usize>) -> Option<String> {
    let key_indent = indent(&lines[item.start]) + 2;
    item.clone().find_map(|i| {
        let line = lines[i].trim_start().trim_start_matches("- ");
        let deep = i == item.start || indent(&lines[i]) == key_indent;
        (deep && key_of(line) == Some("id")).then(|| unquoted(value_of(line)))
    })
}

/// The ids of a file's rules, in order.
pub fn rule_ids(text: &str) -> Vec<String> {
    let l = lines(text);
    let Some((_, block)) = rules_block(&l) else {
        return Vec::new();
    };
    items(&l, &block)
        .iter()
        .filter_map(|i| item_id(&l, i))
        .collect()
}

/// The indentation of the list's dashes (2 when empty).
pub(crate) fn dash_indent(text: &str) -> usize {
    let l = lines(text);
    rules_block(&l)
        .and_then(|(_, b)| items(&l, &b).first().map(|i| indent(&l[i.start])))
        .unwrap_or(2)
}

/// `text` (a rules file, or none: a new one for `dataset`) with `new`
/// items appended to its list.
pub fn with_items(text: Option<&str>, dataset: &str, new: &[Vec<String>]) -> String {
    let start = format!("dataset: {dataset}\nrules:\n");
    let mut l = lines(text.unwrap_or(&start));
    let (at, block) = match rules_block(&l) {
        Some(found) => found,
        None => {
            l.push("rules:".into());
            (l.len() - 1, l.len() - 1..l.len())
        }
    };
    if value_of(&l[at]) == "[]" {
        l[at] = "rules:".into();
    }
    let end = items(&l, &block)
        .last()
        .map_or(block.end, |i| i.end)
        .max(at + 1);
    let added: Vec<String> = new.iter().flatten().cloned().collect();
    l.splice(end..end, added);
    join(&l)
}

/// `text` without the rule `id`; `None` when it has no such rule. A list
/// left empty is written `rules: []`.
pub fn without_rule(text: &str, id: &str) -> Option<String> {
    let mut l = lines(text);
    let (at, block) = rules_block(&l)?;
    let list = items(&l, &block);
    let item = list
        .iter()
        .find(|i| item_id(&l, i).as_deref() == Some(id))?
        .clone();
    l.drain(item);
    if list.len() == 1 {
        l[at] = "rules: []".into();
    }
    Some(join(&l))
}

/// `text` with rule `id`'s severity set; `None` when it has no such rule.
pub fn with_severity(text: &str, id: &str, severity: &str) -> Option<String> {
    let mut l = lines(text);
    let (_, block) = rules_block(&l)?;
    let item = items(&l, &block)
        .into_iter()
        .find(|i| item_id(&l, i).as_deref() == Some(id))?;
    let key_indent = indent(&l[item.start]) + 2;
    let line = format!("{}severity: {severity}", " ".repeat(key_indent));
    let found = item.clone().find(|&i| {
        let t = l[i].trim_start().trim_start_matches("- ");
        (i == item.start || indent(&l[i]) == key_indent) && key_of(t) == Some("severity")
    });
    match found {
        Some(i) if i == item.start => {
            // `- severity: x` opens the item: keep the dash.
            l[i] = format!("{}- severity: {severity}", " ".repeat(key_indent - 2));
        }
        Some(i) => l[i] = line,
        None => l.insert(item.end, line),
    }
    Some(join(&l))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "dataset: d\n# why\nrules:\n  - id: V-1\n    field: Nit\n    check: required\n\n  - id: \"MAP-Nit-format\"\n    field: Nit\n    check: format\n    severity: major\n";

    #[test]
    fn items_are_found_by_id_and_edited() {
        assert_eq!(rule_ids(FILE), ["V-1", "MAP-Nit-format"]);
        let t = with_severity(FILE, "V-1", "minor").unwrap();
        assert!(t.contains("    check: required\n    severity: minor\n\n  - id"));
        let t = with_severity(&t, "MAP-Nit-format", "blocking").unwrap();
        assert!(t.ends_with("    severity: blocking\n"));
        let t = without_rule(&t, "V-1").unwrap();
        assert_eq!(rule_ids(&t), ["MAP-Nit-format"]);
        assert!(
            t.contains("# why\nrules:\n\n  - id: \"MAP-Nit-format\"")
                || t.contains("# why\nrules:\n  - id: \"MAP-Nit-format\"")
        );
        let t = without_rule(&t, "MAP-Nit-format").unwrap();
        assert!(t.contains("rules: []"));
        let t = with_items(
            Some(&t),
            "d",
            &[vec![
                "  - id: X".into(),
                "    field: Nit".into(),
                "    check: unique".into(),
            ]],
        );
        assert_eq!(rule_ids(&t), ["X"]);
        assert!(without_rule(&t, "nope").is_none());
        let n = with_items(
            None,
            "d",
            &[vec![
                "  - id: Y".into(),
                "    field: A".into(),
                "    check: required".into(),
            ]],
        );
        assert_eq!(
            n,
            "dataset: d\nrules:\n  - id: Y\n    field: A\n    check: required\n"
        );
    }
}

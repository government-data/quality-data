//! A rule's keys in one order (decision 0117, point 1), Confiar's: every
//! key with its lines and the comments just above it moves as one; a
//! comment above the rule stays above it, one at the end of the rule stays
//! at its end. Rules written as a flow map (`- { id: … }`) are left.

/// The order of a rule's keys; a key not listed goes after them, in the
/// order it was written.
pub(crate) const ORDER: [&str; 39] = [
    "id",
    "field",
    "for_each",
    "extends",
    "check",
    "when",
    "population",
    "values",
    "in",
    "not_in",
    "min",
    "min_exclusive",
    "max",
    "max_exclusive",
    "pattern",
    "named",
    "max_age",
    "parts",
    "tolerance",
    "key",
    "normalize",
    "ignore",
    "table",
    "if",
    "then",
    "both_ways",
    "from",
    "fails",
    "dimension",
    "on_empty",
    "case",
    "severity",
    "cause",
    "alert",
    "campaign",
    "origin",
    "note",
    "examples",
    "description",
];

fn col(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

/// The key a line at a mapping's column starts, if it is one.
fn key_of(body: &str) -> Option<&str> {
    let end = body.find(':')?;
    let key = &body[..end];
    let next = body[end + 1..].chars().next();
    (!key.is_empty()
        && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && next.is_none_or(|c| c == ' '))
    .then_some(key)
}

/// Where the rules' items are: the `rules:` section's lines, and the
/// column of its items' dashes.
pub(crate) fn rules_section(lines: &[&str]) -> Option<(usize, usize, usize)> {
    let start = lines.iter().position(|l| {
        l.strip_prefix("rules:")
            .is_some_and(|rest| rest.trim().is_empty() || rest.trim_start().starts_with('#'))
    })?;
    let end = lines[start + 1..]
        .iter()
        .position(|l| !l.is_empty() && col(l) == 0 && !l.starts_with(['#', '-']))
        .map_or(lines.len(), |p| start + 1 + p);
    let dash = lines[start + 1..end]
        .iter()
        .find(|l| l.trim_start().starts_with('-'))
        .map(|l| col(l))?;
    Some((start + 1, end, dash))
}

/// The items of the rules section `lines[from..to]` with dashes at `dash`:
/// each item's first line and its end (comments just above an item and
/// the blank lines before them belong to the gap, not to the item).
pub(crate) fn items(lines: &[&str], from: usize, to: usize, dash: usize) -> Vec<(usize, usize)> {
    let starts: Vec<usize> = (from..to)
        .filter(|&i| {
            col(lines[i]) == dash && {
                let body = lines[i].trim_start();
                body.starts_with("- ") || body == "-"
            }
        })
        .collect();
    let mut out = Vec::new();
    for (n, &s) in starts.iter().enumerate() {
        let mut end = starts.get(n + 1).copied().unwrap_or(to);
        // The comments and blank lines just above the next item are its.
        while end > s + 1 {
            let l = lines[end - 1];
            if l.trim().is_empty() || (l.trim_start().starts_with('#') && col(l) <= dash) {
                end -= 1;
            } else {
                break;
            }
        }
        out.push((s, end));
    }
    out
}

/// One key of a rule: its comments above, its lines.
struct Chunk {
    key: String,
    lines: Vec<String>,
}

/// `item` (its first line `- key: …`) with its keys in [`ORDER`]; `None`
/// when it is not a block mapping this can read.
fn reorder_item(item: &[&str], dash: usize) -> Option<Vec<String>> {
    let first = item.first()?;
    let rest = first[dash + 1..].trim_start_matches(' ');
    let k = first.len() - rest.len();
    if rest.starts_with(['{', '[', '#', '"', '\'']) || key_of(rest).is_none() {
        return None;
    }
    let mut chunks: Vec<Chunk> = vec![Chunk {
        key: key_of(rest)?.to_string(),
        lines: vec![format!("{}{rest}", " ".repeat(k))],
    }];
    let mut pending: Vec<String> = Vec::new();
    let mut trailer: Vec<String> = Vec::new();
    for (i, line) in item.iter().enumerate().skip(1) {
        let c = col(line);
        let body = line.trim_start();
        if line.trim().is_empty() {
            // Inside a value when the next line that is not blank is deeper.
            let deeper = item[i + 1..]
                .iter()
                .find(|l| !l.trim().is_empty())
                .is_some_and(|l| col(l) > k);
            if deeper && pending.is_empty() {
                chunks.last_mut()?.lines.push(String::new());
            }
            continue;
        }
        if c < k {
            return None;
        }
        if c == k && body.starts_with('#') {
            pending.push(line.to_string());
            continue;
        }
        if c == k {
            let key = key_of(body)?;
            let mut lines = std::mem::take(&mut pending);
            lines.push(line.to_string());
            chunks.push(Chunk {
                key: key.to_string(),
                lines,
            });
            continue;
        }
        if !pending.is_empty() {
            // A comment at the keys' column followed by a deeper line: keep
            // the order as written.
            let last = chunks.last_mut()?;
            last.lines.append(&mut pending);
        }
        chunks.last_mut()?.lines.push(line.to_string());
    }
    trailer.append(&mut pending);
    let rank = |key: &str| ORDER.iter().position(|k| *k == key).unwrap_or(ORDER.len());
    chunks.sort_by_key(|c| rank(&c.key));
    let mut out: Vec<String> = Vec::new();
    for (n, chunk) in chunks.into_iter().enumerate() {
        for line in chunk.lines {
            if n == 0 && out.iter().all(|l: &String| l.trim_start().starts_with('#')) {
                let body = line.trim_start();
                if body.starts_with('#') {
                    out.push(format!("{}{body}", " ".repeat(dash)));
                    continue;
                }
                out.push(format!(
                    "{}- {}{body}",
                    " ".repeat(dash),
                    " ".repeat(k.saturating_sub(dash + 2))
                ));
                continue;
            }
            out.push(line);
        }
    }
    out.extend(trailer);
    Some(out)
}

/// A YAML value written in flow style: texts in double quotes (the
/// quotes a text does not need go later), maps `{ k: v }`, lists `[a, b]`.
fn flow(v: &serde_json::Value) -> Option<String> {
    use serde_json::Value;
    Some(match v {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => serde_json::to_string(s).ok()?,
        Value::Array(items) => {
            let items: Option<Vec<String>> = items.iter().map(flow).collect();
            format!("[{}]", items?.join(", "))
        }
        Value::Object(map) => {
            let entries: Option<Vec<String>> = map
                .iter()
                .map(|(k, v)| Some(format!("{}: {}", key_text(k)?, flow(v)?)))
                .collect();
            format!("{{ {} }}", entries?.join(", "))
        }
    })
}

fn key_text(k: &str) -> Option<String> {
    if !k.is_empty() && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        Some(k.to_string())
    } else {
        serde_json::to_string(k).ok()
    }
}

/// A rule written as a flow map on one line (`- { id: A, check: … }`) as
/// a block mapping, one key a line; `None` when it is not one.
fn expand_flow(line: &str, dash: usize) -> Option<Vec<String>> {
    let rest = line.get(dash + 1..)?.trim();
    if !rest.starts_with('{') || !rest.ends_with('}') {
        return None;
    }
    let value = crate::quotes::read(&format!("- {rest}"))?;
    let serde_json::Value::Array(items) = value else {
        return None;
    };
    let serde_json::Value::Object(map) = items.into_iter().next()? else {
        return None;
    };
    let pad = " ".repeat(dash + 2);
    let mut out = Vec::new();
    for (n, (k, v)) in map.iter().enumerate() {
        let lead = if n == 0 {
            format!("{}- ", " ".repeat(dash))
        } else {
            pad.clone()
        };
        out.push(format!("{lead}{}: {}", key_text(k)?, flow(v)?));
    }
    (!out.is_empty()).then_some(out)
}

/// `yaml` with every rule written as a flow map on one line written as a
/// block mapping.
pub(crate) fn expand(yaml: &str) -> String {
    let lines: Vec<&str> = yaml.lines().collect();
    let Some((from, to, dash)) = rules_section(&lines) else {
        return yaml.to_string();
    };
    let mut out: Vec<String> = lines[..from].iter().map(|l| l.to_string()).collect();
    let mut at = from;
    for (s, e) in items(&lines, from, to, dash) {
        out.extend(lines[at..s].iter().map(|l| l.to_string()));
        match (e == s + 1).then(|| expand_flow(lines[s], dash)).flatten() {
            Some(item) => out.extend(item),
            None => out.extend(lines[s..e].iter().map(|l| l.to_string())),
        }
        at = e;
    }
    out.extend(lines[at..].iter().map(|l| l.to_string()));
    let mut joined = out.join("\n");
    if yaml.ends_with('\n') {
        joined.push('\n');
    }
    joined
}

/// `yaml` with every rule's keys in order; also the lines of the rules it
/// could not read.
pub(crate) fn reorder(yaml: &str) -> (String, Vec<String>) {
    let lines: Vec<&str> = yaml.lines().collect();
    let Some((from, to, dash)) = rules_section(&lines) else {
        return (yaml.to_string(), Vec::new());
    };
    let mut out: Vec<String> = lines[..from].iter().map(|l| l.to_string()).collect();
    let mut left = Vec::new();
    let mut at = from;
    for (s, e) in items(&lines, from, to, dash) {
        out.extend(lines[at..s].iter().map(|l| l.to_string()));
        match reorder_item(&lines[s..e], dash) {
            Some(item) => out.extend(item),
            None => {
                left.push(format!("{}", s + 1));
                out.extend(lines[s..e].iter().map(|l| l.to_string()));
            }
        }
        at = e;
    }
    out.extend(lines[at..].iter().map(|l| l.to_string()));
    let mut joined = out.join("\n");
    if yaml.ends_with('\n') {
        joined.push('\n');
    }
    (joined, left)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_go_in_order_with_their_comments() {
        let yaml = "rules:\n  # the rule\n  - field: x\n    # why\n    severity: major\n    id: A\n    check: required\n    origin: { process: map }\n";
        let (out, left) = reorder(yaml);
        assert!(left.is_empty());
        assert_eq!(
            out,
            "rules:\n  # the rule\n  - id: A\n    field: x\n    check: required\n    # why\n    severity: major\n    origin: { process: map }\n"
        );
    }

    #[test]
    fn a_flow_rule_is_left_by_reorder_and_expanded_by_expand() {
        let yaml = "rules:\n  - { id: A, check: required }\n";
        let (out, left) = reorder(yaml);
        assert_eq!(out, yaml);
        assert_eq!(left, vec!["2".to_string()]);
        let expanded = expand(yaml);
        assert!(expanded.starts_with("rules:\n  - "), "{expanded}");
        assert_eq!(expanded.lines().count(), 3, "{expanded}");
    }

    #[test]
    fn block_values_move_whole() {
        let yaml =
            "rules:\n  - id: A\n    fails: >-\n      a\n\n      OR b\n    check: expression\n";
        let (out, _) = reorder(yaml);
        assert_eq!(
            out,
            "rules:\n  - id: A\n    check: expression\n    fails: >-\n      a\n\n      OR b\n"
        );
    }
}

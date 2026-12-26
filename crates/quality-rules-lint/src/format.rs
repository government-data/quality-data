//! The formatter (decision 0117): a rules file written one way, as the
//! platform writes it on every save. 0041's tidy, then two spaces a level,
//! a rule's keys in one order, expressions written one way, quotes only
//! where needed, one blank line between rules, a long value folded and a
//! long flow list wrapped. Every step is kept only if the file still means
//! the same ([`meaning`]); a file that does not read is returned as it is.
//! Pure and idempotent: `format(format(x)) == format(x)`.

use serde_json::Value;

use crate::fold::WIDTH;
use crate::quotes::{self, closing, read};
use crate::tidy::{self, EXPRESSIONS, EXPRESSION_SECTIONS};
use crate::{continued, exprs, indent, reorder};

/// What the formatter could not do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Left {
    /// The file does not read: returned as it is.
    Unreadable,
    /// A rule it could not read as a block mapping (a flow map `- { … }`),
    /// left as written; its line in the formatted text.
    Rule { line: usize },
}

/// A file formatted, and what was left as written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Formatted {
    pub yaml: String,
    pub left: Vec<Left>,
}

/// One rule's code as the file writes it: its comments above and its
/// lines, at no indent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleCode {
    /// Its id as written (empty for a rule without one).
    pub id: String,
    /// Its first line in the file, 1-based.
    pub line: usize,
    pub code: String,
}

/// `yaml` formatted (decision 0117); as it is when it does not read.
pub fn format(yaml: &str) -> String {
    format_report(yaml).yaml
}

/// `yaml` formatted, and what was left as written.
pub fn format_report(yaml: &str) -> Formatted {
    let given_back = tidy::lost_values(&continued::repair(yaml));
    let (start, before) = match (meaning(&given_back), meaning(yaml)) {
        (Some(m), _) => (given_back, m),
        (None, Some(m)) => (yaml.to_string(), m),
        (None, None) => {
            return Formatted {
                yaml: yaml.to_string(),
                left: vec![Left::Unreadable],
            }
        }
    };
    let same = |text: &str| meaning(text).as_ref() == Some(&before);
    let keep = |text: String, next: String| if same(&next) { next } else { text };
    let mut text = keep(start.clone(), tidy::whitespace(&start));
    text = keep(text.clone(), key_spaces(&text));
    text = keep(text.clone(), indent::reindent(&text));
    text = keep(text.clone(), reorder::expand(&text));
    let (ordered, _) = reorder::reorder(&text);
    text = keep(text.clone(), ordered);
    text = expressions(&text, &same);
    let steps: [fn(&str) -> String; 4] =
        [tidy::unquote, tidy::spacing, tidy::fold_long, wrap_lists];
    for step in steps {
        text = keep(text.clone(), step(&text));
    }
    let lines: Vec<&str> = text.lines().collect();
    let left = flow_rules(&lines, false);
    Formatted { yaml: text, left }
}

/// `key:   value` as `key: value` (one space after a key's colon), outside
/// block scalars; comments and flow values are left as they are.
fn key_spaces(yaml: &str) -> String {
    let col = |l: &str| l.len() - l.trim_start_matches(' ').len();
    let mut block: Option<usize> = None;
    let mut out: Vec<String> = Vec::new();
    for line in yaml.lines() {
        if let Some(at) = block {
            if line.trim().is_empty() || col(line) > at {
                out.push(line.to_string());
                continue;
            }
            block = None;
        }
        if indent::opens_block(line) {
            block = Some(col(line));
        }
        out.push(collapse_after_key(line).unwrap_or_else(|| line.to_string()));
    }
    let mut joined = out.join("\n");
    if yaml.ends_with('\n') {
        joined.push('\n');
    }
    joined
}

/// `line` with the spaces after its key's colon made one, when it has a
/// key followed by more than one space and a value.
fn collapse_after_key(line: &str) -> Option<String> {
    let mut lead = line.len() - line.trim_start_matches(' ').len();
    while line[lead..].starts_with("- ") {
        lead += 2;
        lead += line[lead..].len() - line[lead..].trim_start_matches(' ').len();
    }
    let rest = &line[lead..];
    let colon = rest.find(':')?;
    let key = &rest[..colon];
    if key.is_empty() || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return None;
    }
    let after = &rest[colon + 1..];
    let value = after.trim_start_matches(' ');
    if after.len() - value.len() < 2 || value.is_empty() || value.starts_with('#') {
        return None;
    }
    Some(format!("{}{key}: {value}", &line[..lead]))
}

/// The rules written as a flow map, by line (`several_lines`: only those
/// written over several lines, which the formatter never rewrites).
pub(crate) fn flow_rules(lines: &[&str], several_lines: bool) -> Vec<Left> {
    let Some((from, to, dash)) = reorder::rules_section(lines) else {
        return Vec::new();
    };
    reorder::items(lines, from, to, dash)
        .into_iter()
        .filter(|&(s, e)| {
            let rest = lines[s][dash + 1..].trim();
            rest.starts_with('{') && (!several_lines || e > s + 1 && !rest.ends_with('}'))
        })
        .map(|(s, _)| Left::Rule { line: s + 1 })
        .collect()
}

/// What a file means, to compare two writings of it: the YAML read, with
/// each expression replaced by its tree (its text when the grammar does
/// not read it). `None` when the YAML does not read.
pub fn meaning(yaml: &str) -> Option<Value> {
    let value = read(yaml)?;
    let Value::Object(top) = value else {
        return Some(value);
    };
    let out = top
        .into_iter()
        .map(|(key, v)| {
            let v = match v {
                Value::Object(entries) if EXPRESSION_SECTIONS.contains(&key.as_str()) => {
                    Value::Object(
                        entries
                            .into_iter()
                            .map(|(name, e)| (name, expression(e)))
                            .collect(),
                    )
                }
                other => walk(other, key == "tables"),
            };
            (key, v)
        })
        .collect();
    Some(Value::Object(out))
}

fn expression(v: Value) -> Value {
    match v {
        Value::String(s) => Value::String(exprs::meaning(&s)),
        other => other,
    }
}

fn walk(v: Value, tables: bool) -> Value {
    match v {
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(k, v)| {
                    let v = if !tables && EXPRESSIONS.contains(&k.as_str()) {
                        expression(v)
                    } else {
                        walk(v, tables)
                    };
                    (k, v)
                })
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.into_iter().map(|i| walk(i, tables)).collect()),
        other => other,
    }
}

fn col(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

/// One expression rewritten: lines `from..to` become `line`.
struct Edit {
    from: usize,
    to: usize,
    line: String,
}

/// Every expression written one way: as many edits as keep the file's
/// meaning (all at once, else one by one).
fn expressions(yaml: &str, same: &dyn Fn(&str) -> bool) -> String {
    let lines: Vec<&str> = yaml.lines().collect();
    let edits = expression_edits(&lines);
    if edits.is_empty() {
        return yaml.to_string();
    }
    let all = apply(&lines, &edits, yaml);
    if same(&all) {
        return all;
    }
    let mut kept: Vec<Edit> = Vec::new();
    for edit in edits {
        kept.push(edit);
        if !same(&apply(&lines, &kept, yaml)) {
            kept.pop();
        }
    }
    apply(&lines, &kept, yaml)
}

fn apply(lines: &[&str], edits: &[Edit], yaml: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut at = 0;
    for e in edits {
        out.extend(lines[at..e.from].iter().map(|l| l.to_string()));
        out.push(e.line.clone());
        at = e.to;
    }
    out.extend(lines[at..].iter().map(|l| l.to_string()));
    let mut joined = out.join("\n");
    if yaml.ends_with('\n') {
        joined.push('\n');
    }
    joined
}

/// A text as a double-quoted YAML value; `None` with a control character.
fn double_quoted(text: &str) -> Option<String> {
    if text.chars().any(char::is_control) {
        return None;
    }
    Some(format!(
        "\"{}\"",
        text.replace('\\', "\\\\").replace('"', "\\\"")
    ))
}

/// The expressions of `lines` a rewrite changes or puts on one line.
fn expression_edits(lines: &[&str]) -> Vec<Edit> {
    let mut out = Vec::new();
    let mut section = String::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        if line.starts_with(|c: char| c.is_ascii_alphabetic()) {
            section = line.split(':').next().unwrap_or_default().to_string();
        }
        match expression_at(lines, i, &section) {
            Some(edit) => {
                i = edit.to;
                out.push(edit);
            }
            None => i += 1,
        }
    }
    out
}

/// The edit of the expression at line `i`, if one is there and changes.
fn expression_at(lines: &[&str], i: usize, section: &str) -> Option<Edit> {
    let line = lines[i];
    let spaces = col(line);
    let body = &line[spaces..];
    let dash = if body.starts_with("- ") { 2 } else { 0 };
    let (key, value) = body[dash..].split_once(':')?;
    let key_ok = !key.is_empty() && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    if !key_ok || !(value.is_empty() || value.starts_with(' ')) {
        return None;
    }
    let entry = spaces == 2 && dash == 0 && EXPRESSION_SECTIONS.contains(&section);
    let expression = entry || (EXPRESSIONS.contains(&key) && section != "tables");
    if !expression {
        return None;
    }
    let value = value.trim();
    let key_col = spaces + dash;
    let prefix = &line[..key_col];
    let deeper =
        |j: usize| j < lines.len() && (lines[j].trim().is_empty() || col(lines[j]) > key_col);
    let (text, to, comment) = match value.as_bytes().first()? {
        b'|' | b'>' => {
            if !matches!(value, "|" | "|-" | ">" | ">-") {
                return None;
            }
            let mut j = i + 1;
            let mut last = i;
            while deeper(j) {
                if !lines[j].trim().is_empty() {
                    last = j;
                }
                j += 1;
            }
            if last == i {
                return None;
            }
            let parts: Vec<&str> = lines[i + 1..=last].iter().map(|l| l.trim()).collect();
            let joiner = if value.starts_with('|') { "\n" } else { " " };
            (parts.join(joiner), last + 1, None)
        }
        b'"' | b'\'' => {
            let (end, text) = closing(value, 0)?;
            let rest = value[end..].trim();
            if !(rest.is_empty() || rest.starts_with('#')) {
                return None;
            }
            (text?, i + 1, (!rest.is_empty()).then(|| rest.to_string()))
        }
        b'[' | b'{' | b'&' | b'*' | b'!' | b'#' | b'%' | b'@' | b'`' => return None,
        _ => {
            if deeper(i + 1) && lines.get(i + 1).is_some_and(|l| !l.trim().is_empty()) {
                return None; // a plain value continued on the lines below
            }
            let (text, comment) = match value.split_once(" #") {
                Some((t, c)) => (t.trim_end(), Some(format!("#{c}"))),
                None => (value, None),
            };
            (text.to_string(), i + 1, comment)
        }
    };
    let normal = exprs::normalize(&text)?;
    let quoted = double_quoted(&normal)?;
    let new = match comment {
        Some(c) => format!("{prefix}{key}: {quoted} {c}"),
        None => format!("{prefix}{key}: {quoted}"),
    };
    // A value already written one way on one line, plain or in double
    // quotes, stays as it is (the quotes are `unquote`'s).
    if to == i + 1 && normal == text && !value.starts_with('\'') {
        return None;
    }
    Some(Edit {
        from: i,
        to,
        line: new,
    })
}

/// A flow list of one line over the width, wrapped: its items packed in
/// lines two spaces under its key.
fn wrap_lists(yaml: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    for line in yaml.lines() {
        match wrapped(line) {
            Some(lines) => out.extend(lines),
            None => out.push(line.to_string()),
        }
    }
    let mut joined = out.join("\n");
    if yaml.ends_with('\n') {
        joined.push('\n');
    }
    joined
}

fn wrapped(line: &str) -> Option<Vec<String>> {
    if line.chars().count() <= WIDTH {
        return None;
    }
    let spaces = col(line);
    let body = &line[spaces..];
    let dash = if body.starts_with("- ") { 2 } else { 0 };
    let (key, value) = body[dash..].split_once(": ")?;
    if key.is_empty() || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return None;
    }
    let value = value.trim_end();
    let inner = value.strip_prefix('[')?.strip_suffix(']')?;
    let items = top_level_items(inner)?;
    let pad = " ".repeat(spaces + dash + 2);
    let mut lines = vec![format!("{}{key}: [", &line[..spaces + dash])];
    for (n, item) in items.iter().enumerate() {
        let last = n + 1 == items.len();
        let piece = if last {
            format!("{item}]")
        } else {
            format!("{item},")
        };
        let current = lines.last_mut()?;
        let open = current.ends_with('[');
        let width = current.chars().count() + piece.chars().count() + usize::from(!open);
        if open || width <= WIDTH {
            if !open {
                current.push(' ');
            }
            current.push_str(&piece);
        } else {
            lines.push(format!("{pad}{piece}"));
        }
    }
    (lines.len() > 1).then_some(lines)
}

/// A flow list's items, split at its commas outside quotes; `None` with a
/// nested flow, a comment or an open quote.
fn top_level_items(inner: &str) -> Option<Vec<String>> {
    let mut items = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    for c in inner.chars() {
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                }
                current.push(c);
            }
            None => match c {
                '"' | '\'' => {
                    quote = Some(c);
                    current.push(c);
                }
                '[' | ']' | '{' | '}' | '#' => return None,
                ',' => items.push(std::mem::take(&mut current).trim().to_string()),
                _ => current.push(c),
            },
        }
    }
    if quote.is_some() {
        return None;
    }
    let last = current.trim().to_string();
    if !last.is_empty() {
        items.push(last);
    }
    (!items.is_empty() && items.iter().all(|i| !i.is_empty())).then_some(items)
}

/// Each rule's code in `yaml` (formatted or not): its comments just above
/// and its lines, at no indent.
pub fn rules_code(yaml: &str) -> Vec<RuleCode> {
    let lines: Vec<&str> = yaml.lines().collect();
    let Some((from, to, dash)) = reorder::rules_section(&lines) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut gap_start = from;
    for (s, e) in reorder::items(&lines, from, to, dash) {
        let mut c = s;
        while c > gap_start && lines[c - 1].trim_start().starts_with('#') {
            c -= 1;
        }
        let mut block: Vec<String> = lines[c..e]
            .iter()
            .map(|l| {
                let cut = col(l).min(dash);
                l[cut..].to_string()
            })
            .collect();
        while block.last().is_some_and(|l| l.trim().is_empty()) {
            block.pop();
        }
        let code = block.join("\n");
        let id = read(&code)
            .and_then(|v| match v {
                Value::Array(items) => items.into_iter().next(),
                _ => None,
            })
            .and_then(|item| match item.get("id") {
                Some(Value::String(id)) => Some(id.clone()),
                Some(Value::Number(n)) => Some(n.to_string()),
                _ => None,
            })
            .unwrap_or_default();
        out.push(RuleCode {
            id,
            line: s + 1,
            code,
        });
        gap_start = e;
    }
    out
}

/// Whether `yaml` reads but is not written as the formatter writes it.
pub fn unformatted(yaml: &str) -> bool {
    quotes::read(yaml).is_some() && format(yaml) != yaml
}

#[cfg(test)]
mod tests {
    use super::*;

    const MESSY: &str = "dataset: d\nrules:\n    # leading\n    - field: \"Activo\"\n      severity: blocking\n      id: V-1\n      check: \"expression\"\n      fails: \"is_empty(Activo)   or Activo = 0\"\n      dimension: completeness\n    - id: V-2\n      field: Edad\n      check: range\n      min: 0\n";

    #[test]
    fn a_messy_file_is_formatted() {
        let out = format(MESSY);
        assert_eq!(
            out,
            "dataset: d\nrules:\n  # leading\n  - id: V-1\n    field: Activo\n    check: expression\n    fails: is_empty(Activo) OR Activo = 0\n    dimension: completeness\n    severity: blocking\n\n  - id: V-2\n    field: Edad\n    check: range\n    min: 0\n"
        );
        assert_eq!(format(&out), out);
        assert_eq!(meaning(&out), meaning(MESSY));
    }

    #[test]
    fn one_space_after_a_keys_colon() {
        let yaml = "rules:\n  - id:   A\n    check:    required\n    note: |\n      a:   b\n";
        assert_eq!(
            key_spaces(yaml),
            "rules:\n  - id: A\n    check: required\n    note: |\n      a:   b\n"
        );
    }

    #[test]
    fn a_file_that_does_not_read_is_left() {
        let broken = "rules:\n  - id: [\n";
        let f = format_report(broken);
        assert_eq!(f.yaml, broken);
        assert_eq!(f.left, vec![Left::Unreadable]);
    }

    #[test]
    fn each_rule_has_its_code() {
        let code = rules_code(&format(MESSY));
        assert_eq!(code.len(), 2);
        assert_eq!(code[0].id, "V-1");
        assert!(code[0]
            .code
            .starts_with("# leading\n- id: V-1\n  field: Activo"));
        assert_eq!(code[1].id, "V-2");
    }

    #[test]
    fn a_long_list_is_wrapped() {
        let items: Vec<String> = (0..40).map(|n| format!("VALOR{n}")).collect();
        let yaml = format!(
            "rules:\n  - id: A\n    field: x\n    check: domain\n    in: [{}]\n",
            items.join(", ")
        );
        let out = format(&yaml);
        assert!(out.lines().all(|l| l.chars().count() <= WIDTH), "{out}");
        assert_eq!(meaning(&out), meaning(&yaml));
        assert_eq!(format(&out), out);
    }
}

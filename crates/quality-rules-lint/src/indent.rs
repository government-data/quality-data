//! Two spaces a level (decision 0117, point 1): block mappings and
//! sequences re-indented; what a line carries on to the next ones (a block
//! value `|`/`>`, a flow `[`/`{` or a quote left open) moves with it,
//! keeping its own layout. The caller keeps the result only if the file
//! still means the same.

/// What a line leaves open for the lines after it.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Open {
    /// Brackets of a flow not closed yet.
    pub depth: usize,
    /// A quote not closed yet.
    pub quote: Option<char>,
}

impl Open {
    pub(crate) fn is_open(self) -> bool {
        self.depth > 0 || self.quote.is_some()
    }
}

/// `line`'s text read on from `open`: what stays open after it.
pub(crate) fn scan(line: &str, mut open: Open) -> Open {
    let mut prev = ' ';
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match open.quote {
            Some('\'') => {
                if c == '\'' {
                    if chars.peek() == Some(&'\'') {
                        chars.next();
                    } else {
                        open.quote = None;
                    }
                }
            }
            Some(_) => {
                if c == '\\' {
                    chars.next();
                } else if c == '"' {
                    open.quote = None;
                }
            }
            None => match c {
                '#' if prev == ' ' || prev == '\t' => break,
                '"' | '\'' if starts_value(prev) || open.depth > 0 && starts_value(prev) => {
                    open.quote = Some(c);
                }
                '[' | '{' if starts_value(prev) || open.depth > 0 => open.depth += 1,
                ']' | '}' if open.depth > 0 => open.depth -= 1,
                _ => {}
            },
        }
        prev = c;
    }
    open
}

/// Whether a value may start after `prev` (a quote or a bracket there
/// opens something; inside a plain word it is just a character).
fn starts_value(prev: char) -> bool {
    matches!(prev, ' ' | '\t' | ':' | '-' | ',' | '[' | '{' | '?')
}

/// Whether `line` ends in a block value's header (`key: |`, `- >-`).
pub(crate) fn opens_block(line: &str) -> bool {
    let body = strip_comment(line).trim_end();
    let (before, last) = match body.rsplit_once(' ') {
        Some((before, last)) => (before.trim_end(), last),
        None => ("", body),
    };
    let header = last.len() <= 3
        && last.starts_with(['|', '>'])
        && last[1..]
            .chars()
            .all(|c| matches!(c, '-' | '+') || c.is_ascii_digit());
    header && (before.is_empty() || before.ends_with(':') || before.ends_with('-'))
}

/// `line` without a comment at its end (outside quotes).
fn strip_comment(line: &str) -> &str {
    let mut quote: Option<char> = None;
    let mut prev = ' ';
    for (i, c) in line.char_indices() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '#' && (prev == ' ' || i == 0) => return &line[..i],
            None if (c == '"' || c == '\'') && starts_value(prev) => quote = Some(c),
            None => {}
        }
        prev = c;
    }
    line
}

fn col(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

/// `yaml` with its block levels two spaces apart.
pub(crate) fn reindent(yaml: &str) -> String {
    // Levels as (column written, column now); the root first.
    let mut levels: Vec<(isize, isize)> = vec![(-1, -2)];
    let mut out: Vec<String> = Vec::new();
    // A block value's or an open flow's lines: (the owner's column, the
    // shift its lines take).
    let mut block: Option<(usize, isize)> = None;
    let mut open = Open::default();
    let mut carried: isize = 0;
    for line in yaml.lines() {
        let c = col(line);
        let blank = line.trim().is_empty();
        if let Some((owner, shift)) = block {
            if blank || c > owner {
                out.push(shifted(line, shift));
                continue;
            }
            block = None;
        }
        if open.is_open() {
            out.push(shifted(line, carried));
            open = scan(line, open);
            continue;
        }
        if blank {
            out.push(String::new());
            continue;
        }
        let ci = c as isize;
        while levels.last().is_some_and(|&(o, _)| o > ci) {
            levels.pop();
        }
        let (top_o, top_n) = *levels.last().unwrap_or(&(-1, -2));
        let new = if top_o == ci { top_n } else { top_n + 2 };
        let body = &line[c..];
        let comment = body.starts_with('#');
        if !comment && top_o != ci {
            levels.push((ci, new));
        }
        let mut text = format!("{}{body}", " ".repeat(new.max(0) as usize));
        let mut owner_col = c;
        if !comment && (body.starts_with("- ") || body == "-") {
            // A sequence's item: what follows the dash is a level of its own.
            let rest = body[1..].trim_start_matches(' ');
            if !rest.is_empty() && !rest.starts_with('#') {
                let content = (line.len() - rest.len()) as isize;
                levels.push((content, new + 2));
                text = format!("{}- {rest}", " ".repeat(new.max(0) as usize));
                owner_col = content as usize;
            }
        }
        let shift = new - ci;
        if !comment {
            if opens_block(line) {
                // A block value's lines are deeper than the key that owns it
                // (the dash, for an item that is only the value).
                let header_only = body[1..].trim_start().starts_with(['|', '>']);
                let owner = if header_only { c } else { owner_col };
                block = Some((owner, shift));
            }
            open = scan(line, Open::default());
            carried = text.len() as isize - line.len() as isize;
        }
        out.push(text);
    }
    let mut joined = out.join("\n");
    if yaml.ends_with('\n') {
        joined.push('\n');
    }
    joined
}

/// `line` moved right (or left) by `shift`, never past its first character.
fn shifted(line: &str, shift: isize) -> String {
    if line.trim().is_empty() {
        return String::new();
    }
    let c = col(line) as isize;
    let new = (c + shift).max(0) as usize;
    format!("{}{}", " ".repeat(new), &line[col(line)..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn four_spaces_become_two() {
        let yaml = "rules:\n    - id: A\n      field: x\n      origin:\n          process: map\n";
        assert_eq!(
            reindent(yaml),
            "rules:\n  - id: A\n    field: x\n    origin:\n      process: map\n"
        );
    }

    #[test]
    fn a_block_value_moves_with_its_key() {
        let yaml = "rules:\n    - id: A\n      fails: >-\n            a\n            OR b\n";
        assert_eq!(
            reindent(yaml),
            "rules:\n  - id: A\n    fails: >-\n          a\n          OR b\n"
        );
    }

    #[test]
    fn two_spaces_stay() {
        let yaml = "dataset: d\nrules:\n  - id: A\n    in: [a,\n      b]\n    note: x\n";
        assert_eq!(reindent(yaml), yaml);
    }
}

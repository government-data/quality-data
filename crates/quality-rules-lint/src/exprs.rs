//! An expression written one way (decision 0117, point 1): the grammar's
//! keywords upper-case, whitespace one space, trimmed. Text literals
//! (`'…'`), quoted identifiers (`"…"`), field and function names and the
//! parameter `:cut` are left as written, and nothing moves. The result is
//! kept only if its tree is the expression's own; a text the grammar does
//! not read is left as written.

use quality_rules_tree::parse_expr;

/// The grammar's words that are written upper-case: those no field can be
/// named, then those a field may be (`Day`), tried after.
const KEYWORDS: [&str; 21] = [
    "AND", "OR", "NOT", "IS", "NULL", "IN", "BETWEEN", "LIKE", "ILIKE", "ESCAPE", "CASE", "WHEN",
    "THEN", "ELSE", "END", "TRUE", "FALSE", "CAST", "AS", "INTERVAL", "DISTINCT",
];
const UNITS: [&str; 8] = [
    "YEAR", "YEARS", "MONTH", "MONTHS", "DAY", "DAYS", "FROM", "UNKNOWN",
];

/// `text` with its keywords upper-case (`upper`: 2 all, 1 those no field
/// is named, 0 none) and every run of whitespace outside quotes one
/// space, trimmed.
fn rewrite(text: &str, upper: u8) -> String {
    let chars: Vec<char> = text.trim().chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\'' || c == '"' {
            // A quoted text or identifier, its doubled quotes included.
            out.push(c);
            i += 1;
            while i < chars.len() {
                out.push(chars[i]);
                if chars[i] == c {
                    if chars.get(i + 1) == Some(&c) {
                        out.push(c);
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }
        if c.is_whitespace() {
            while i < chars.len() && chars[i].is_whitespace() {
                i += 1;
            }
            out.push(' ');
            continue;
        }
        if c.is_ascii_alphanumeric() || c == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            let before = start.checked_sub(1).map(|b| chars[b]);
            let named = matches!(before, Some(':' | '.'));
            let upper_word = word.to_ascii_uppercase();
            let keyword = (upper >= 1 && KEYWORDS.contains(&upper_word.as_str()))
                || (upper >= 2 && UNITS.contains(&upper_word.as_str()));
            if keyword && !named && !c.is_ascii_digit() {
                out.push_str(&upper_word);
            } else {
                out.push_str(&word);
            }
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

/// `text` written one way, if its tree stays the same; `None` when the
/// grammar does not read it (left as written).
pub(crate) fn normalize(text: &str) -> Option<String> {
    let before = parse_expr(text).ok()?;
    [2, 1, 0].into_iter().find_map(|upper| {
        let after = rewrite(text, upper);
        (parse_expr(&after).ok().as_ref() == Some(&before)).then_some(after)
    })
}

/// What an expression means, to compare: its tree, or its text when the
/// grammar does not read it.
pub(crate) fn meaning(text: &str) -> String {
    match parse_expr(text) {
        Ok(tree) => format!("\u{0}tree:{tree:?}"),
        Err(_) => text.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keywords_go_upper_case_and_spaces_single() {
        assert_eq!(
            normalize("  is_empty(a)   or  a = 0\n and b is not null ").as_deref(),
            Some("is_empty(a) OR a = 0 AND b IS NOT NULL")
        );
    }

    #[test]
    fn literals_identifiers_and_the_cut_are_untouched() {
        let text = "Estado = 'and  or' AND \"Not\" in ('x') and days_between(F, :cut) > 1";
        assert_eq!(
            normalize(text).as_deref(),
            Some("Estado = 'and  or' AND \"Not\" IN ('x') AND days_between(F, :cut) > 1")
        );
    }

    #[test]
    fn what_does_not_read_is_left() {
        assert_eq!(normalize("a = = b"), None);
    }

    #[test]
    fn a_field_named_as_a_keyword_keeps_its_case() {
        // `Day` is a field here; upper-case it would still be one, but the
        // tree compares names as written, so only the spaces change.
        assert_eq!(
            normalize("Day  > 3 and x = 1").as_deref(),
            Some("Day > 3 AND x = 1")
        );
    }
}

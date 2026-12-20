//! What a regular expression uses that Trino's RE2J (`deprecated.regex-
//! library=RE2J`, the engine-trino module) refuses or reads otherwise than
//! `java.util.regex` (`QR010`, decision 0033 point 6). Each case was run on
//! Trino 484 with RE2J and on Java 25 (`tests/re2j.rs` keeps them): refused,
//! the rule fails when it runs; read otherwise, it passes or fails records
//! it should not. What RE2J takes and means alike (`(?i)`, `(?P<n>…)`,
//! `\p{L}`, `\p{Latin}`, `[[:alpha:]]`, `\Q…\E`, `\x{41}`, `\A`, `\z`) is
//! not said.

/// The letters RE2J takes after `\`; any other is refused.
const ESCAPES: &str = "aftnrvxdDsSwWbBAzpPQE";

/// Java's own `\p{…}` names, which RE2J refuses (`IsLatin`, `InBasicLatin`,
/// `javaLowerCase`, the POSIX ones).
const JAVA_PROPERTIES: [&str; 13] = [
    "Lower", "Upper", "ASCII", "Alpha", "Digit", "Alnum", "Punct", "Graph", "Print", "Blank",
    "Cntrl", "XDigit", "Space",
];

/// RE2J's largest repeat count.
const MAX_REPEAT: u32 = 1000;

/// The first construct of `pattern` RE2J lacks or reads otherwise, as
/// written; `None` when it reads it as Java does.
pub(crate) fn unsupported(pattern: &str) -> Option<String> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut i = 0;
    let mut in_class = false;
    // The quantifier just read, unescaped (`*`, `{1,2}`…): another after it
    // is a possessive or nested one.
    let mut quantifier: Option<String> = None;
    while i < chars.len() {
        let c = chars[i];
        if c == '\\' {
            let (len, found) = escape(&chars[i..]);
            if found.is_some() {
                return found;
            }
            i += len;
            quantifier = None;
            continue;
        }
        if in_class {
            match c {
                '[' if chars.get(i + 1) == Some(&':') => {
                    // A POSIX class, `[:alpha:]`: RE2J's own.
                    let end = find(&chars, i + 2, ":]").unwrap_or(chars.len());
                    i = end + 2;
                    continue;
                }
                '[' => return Some("[…[…]]".into()),
                '&' if chars.get(i + 1) == Some(&'&') => return Some("&&".into()),
                ']' => in_class = false,
                _ => {}
            }
            i += 1;
            continue;
        }
        match c {
            '[' => {
                in_class = true;
                i += 1;
                // `]` right after `[` or `[^` is a member, not the end.
                if chars.get(i) == Some(&'^') {
                    i += 1;
                }
                if chars.get(i) == Some(&']') {
                    i += 1;
                }
                quantifier = None;
                continue;
            }
            '(' if chars.get(i + 1) == Some(&'?') => {
                if let Some(found) = group(&chars[i..]) {
                    return Some(found);
                }
                quantifier = None;
            }
            '*' | '+' | '?' => {
                if let Some(q) = quantifier.take() {
                    if c == '?' {
                        i += 1; // lazy: RE2J's too
                        continue;
                    }
                    return Some(format!("{q}{c}"));
                }
                quantifier = Some(c.to_string());
            }
            '{' => match repeat(&chars[i..]) {
                Some((text, n)) => {
                    if n > MAX_REPEAT {
                        return Some(text);
                    }
                    if let Some(q) = quantifier.take() {
                        return Some(format!("{q}{text}"));
                    }
                    i += text.chars().count();
                    quantifier = Some(text);
                    continue;
                }
                None => quantifier = None,
            },
            _ => quantifier = None,
        }
        i += 1;
    }
    None
}

/// An escape at the start of `chars`: how many characters it takes, and
/// what RE2J lacks in it.
fn escape(chars: &[char]) -> (usize, Option<String>) {
    let Some(&next) = chars.get(1) else {
        return (1, None);
    };
    match next {
        // A backreference (refused); `\0`, Java's octal (read as NUL).
        '1'..='9' | '0' => (2, Some(format!("\\{next}"))),
        // Java: any vertical space; RE2J: the vertical tab only.
        'v' => (2, Some("\\v".into())),
        'Q' => {
            // Taken as written up to `\E`.
            let end = find(chars, 2, "\\E").map_or(chars.len(), |e| e + 2);
            (end, None)
        }
        'p' | 'P' if chars.get(2) == Some(&'{') => {
            let end = find(chars, 3, "}").unwrap_or(chars.len());
            let name: String = chars[3..end.min(chars.len())].iter().collect();
            let java = name.starts_with("Is")
                || name.starts_with("In")
                || name.starts_with("java")
                || JAVA_PROPERTIES.contains(&name.as_str());
            let text: String = chars[..(end + 1).min(chars.len())].iter().collect();
            (end + 1, java.then_some(text))
        }
        c if c.is_ascii_alphabetic() && !ESCAPES.contains(c) => (2, Some(format!("\\{c}"))),
        _ => (2, None),
    }
}

/// A group `(?…` at the start of `chars`: what RE2J lacks in it. RE2J
/// takes `(?:`, `(?P<name>`, `(?<name>` with an ASCII name and the flags
/// `i`, `m`, `s` (`U` it takes, but as "ungreedy", Java's "Unicode
/// classes").
fn group(chars: &[char]) -> Option<String> {
    let shown = |n: usize| -> String { chars.iter().take(2 + n).collect() };
    match chars.get(2) {
        Some(':') => None,
        Some('P') if chars.get(3) == Some(&'<') => None,
        Some('<') if matches!(chars.get(3), Some('=' | '!')) => Some(shown(2)),
        Some('<') => {
            let name: String = chars.iter().skip(3).take_while(|c| **c != '>').collect();
            let ascii =
                !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
            (!ascii).then(|| format!("(?<{name}>"))
        }
        _ => {
            let flags: String = chars
                .iter()
                .skip(2)
                .take_while(|c| matches!(c, 'i' | 'm' | 's' | 'U' | '-'))
                .collect();
            let read = flags.chars().count();
            if !matches!(chars.get(2 + read), Some(':' | ')')) {
                return Some(shown(read + 1));
            }
            flags.contains('U').then(|| "(?U".to_string())
        }
    }
}

/// A repetition `{n}`, `{n,}` or `{n,m}` at the start of `chars`: as
/// written and its largest count; `None` when the braces are literal.
fn repeat(chars: &[char]) -> Option<(String, u32)> {
    let end = chars.iter().position(|c| *c == '}')?;
    let inside: String = chars[1..end].iter().collect();
    let (low, high) = inside.split_once(',').unwrap_or((&inside, &inside));
    let low: u32 = count(low)?;
    let high: u32 = if high.is_empty() { low } else { count(high)? };
    Some((chars[..=end].iter().collect(), low.max(high)))
}

/// A repeat count: digits only.
fn count(s: &str) -> Option<u32> {
    if s.is_empty() || !s.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

/// Where `what` starts in `chars`, from `from`.
fn find(chars: &[char], from: usize, what: &str) -> Option<usize> {
    let what: Vec<char> = what.chars().collect();
    (from..chars.len()).find(|&i| chars[i..].starts_with(&what))
}

#[cfg(test)]
mod tests {
    use super::unsupported;

    #[test]
    fn says_the_construct_as_written() {
        for (pattern, construct) in [
            ("(a)\\1", "\\1"),
            ("a{1,2}+b", "{1,2}+"),
            ("a(?x) b", "(?x"),
            ("\\p{IsLatin}", "\\p{IsLatin}"),
            ("[a[bc]]", "[…[…]]"),
            ("a{1001}", "{1001}"),
            ("(?<año>a)", "(?<año>"),
        ] {
            assert_eq!(
                unsupported(pattern).as_deref(),
                Some(construct),
                "{pattern}"
            );
        }
        for pattern in [
            "\\++",
            "\\\\1",
            "a+?",
            "\\Q(?=\\E",
            "[[:alpha:]]+",
            "(?P<n>a)",
        ] {
            assert_eq!(unsupported(pattern), None, "{pattern}");
        }
    }
}

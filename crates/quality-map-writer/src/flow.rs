//! A one-line flow map (`{ column: "a", type: text, roles: [x] }`) as its
//! pairs in order, each value as written, and back.

/// The pairs of `{ … }`, or `None` when the text is not a flow map.
pub(crate) fn pairs(text: &str) -> Option<Vec<(String, String)>> {
    let inner = text.trim().strip_prefix('{')?.strip_suffix('}')?;
    let mut out = Vec::new();
    for part in split_top(inner) {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let (k, v) = part.split_once(':')?;
        out.push((k.trim().to_string(), v.trim().to_string()));
    }
    Some(out)
}

/// `text` cut at its top-level commas (not inside quotes, `[]` or `{}`).
fn split_top(text: &str) -> Vec<String> {
    let (mut parts, mut current, mut depth, mut quote) = (Vec::new(), String::new(), 0i32, None);
    for c in text.chars() {
        match (quote, c) {
            (Some(q), _) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '[' | '{') => depth += 1,
            (None, ']' | '}') => depth -= 1,
            (None, ',') if depth == 0 => {
                parts.push(std::mem::take(&mut current));
                continue;
            }
            _ => {}
        }
        current.push(c);
    }
    parts.push(current);
    parts
}

/// The pairs as `{ k: v, … }`.
pub(crate) fn render(pairs: &[(String, String)]) -> String {
    let inner: Vec<String> = pairs.iter().map(|(k, v)| format!("{k}: {v}")).collect();
    format!("{{ {} }}", inner.join(", "))
}

/// `pairs` with `key` set to `value` (in place, or last), or removed.
pub(crate) fn set(pairs: &mut Vec<(String, String)>, key: &str, value: Option<&str>) {
    let at = pairs.iter().position(|(k, _)| k == key);
    match (at, value) {
        (Some(i), Some(v)) => pairs[i].1 = v.to_string(),
        (None, Some(v)) => pairs.push((key.to_string(), v.to_string())),
        (Some(i), None) => {
            pairs.remove(i);
        }
        (None, None) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairs_keep_their_order_and_text() {
        let mut p = pairs(r#"{ column: "a, b", type: text, roles: [x, y] }"#).unwrap();
        assert_eq!(p[0], ("column".into(), r#""a, b""#.into()));
        set(&mut p, "roles", Some("[x]"));
        set(&mut p, "negatives", Some("true"));
        set(&mut p, "type", None);
        assert_eq!(
            render(&p),
            r#"{ column: "a, b", roles: [x], negatives: true }"#
        );
    }
}

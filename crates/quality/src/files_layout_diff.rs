//! What a layout's save changed (decision 0114, amendment of 2026-12-27,
//! ruling 9): the paths of the items whose value differs between the
//! version before and the one saved, `columns.saldo.type`,
//! `format.records.encabezado.fields.total.end`, `checks.registros`…,
//! never a value. Who confirmed an item and when, and a detected item's
//! confidence, are not changes. Pure; kept with the save
//! (`quality.layout_changes`) beside its audit entry.

use serde_json::Value;

/// The largest number of paths kept for one save.
pub const MAX_PATHS: usize = 200;

/// An item's value: an `{value, origin…}` item is its `value`.
fn plain(v: &Value) -> &Value {
    match v {
        Value::Object(o) if o.contains_key("value") && o.contains_key("origin") => &o["value"],
        _ => v,
    }
}

/// An array element's key: its `name` when it has one, else its place.
fn key_of(i: usize, v: &Value) -> String {
    v.get("name")
        .and_then(Value::as_str)
        .map_or_else(|| i.to_string(), str::to_owned)
}

fn walk(path: &str, a: Option<&Value>, b: Option<&Value>, out: &mut Vec<String>) {
    if out.len() >= MAX_PATHS {
        return;
    }
    let (a, b) = (a.map(plain), b.map(plain));
    let at = |k: &str| {
        if path.is_empty() {
            k.to_owned()
        } else {
            format!("{path}.{k}")
        }
    };
    match (a, b) {
        (Some(Value::Object(x)), Some(Value::Object(y))) => {
            let mut keys: Vec<&String> = x.keys().chain(y.keys()).collect();
            keys.sort();
            keys.dedup();
            for k in keys {
                walk(&at(k), x.get(k), y.get(k), out);
            }
        }
        (Some(Value::Array(x)), Some(Value::Array(y)))
            if x.iter().chain(y).all(|v| v.get("name").is_some()) =>
        {
            let named = |v: &[Value]| -> Vec<(String, Value)> {
                v.iter()
                    .enumerate()
                    .map(|(i, e)| (key_of(i, e), e.clone()))
                    .collect()
            };
            let (x, y) = (named(x), named(y));
            let mut keys: Vec<&String> = x.iter().chain(&y).map(|(k, _)| k).collect();
            keys.sort();
            keys.dedup();
            for k in keys {
                let a = x.iter().find(|(n, _)| n == k).map(|(_, e)| e);
                let b = y.iter().find(|(n, _)| n == k).map(|(_, e)| e);
                walk(&at(k), a, b, out);
            }
            let order =
                |v: &[(String, Value)]| v.iter().map(|(k, _)| k.clone()).collect::<Vec<_>>();
            if out.len() < MAX_PATHS && order(&x) != order(&y) && x.len() == y.len() {
                out.push(format!("{path}.order"));
            }
        }
        (x, y) if x != y => out.push(if path.is_empty() {
            ".".into()
        } else {
            path.into()
        }),
        _ => {}
    }
}

/// The items `after` changed from `before` (none: a first save).
#[must_use]
pub fn changed(before: Option<&Value>, after: &Value) -> Vec<String> {
    let mut out = Vec::new();
    match before {
        None => {}
        Some(b) => walk("", Some(b), Some(after), &mut out),
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn item(v: Value, origin: &str) -> Value {
        json!({ "value": v, "origin": origin, "confidence": 80 })
    }

    #[test]
    fn only_values_are_changes() {
        let a = json!({ "encoding": item(json!("utf8"), "detected"),
            "columns": [ { "name": "a", "type": item(json!({"kind":"text"}), "detected") },
                         { "name": "b", "start": 1, "end": 3 } ] });
        let mut b = a.clone();
        b["encoding"] = json!({ "value": "utf8", "origin": "confirmed", "by": "x", "at": "t" });
        assert!(changed(Some(&a), &b).is_empty());
        b["columns"][1]["end"] = json!(4);
        b["columns"][0]["type"] = item(json!({"kind":"integer"}), "confirmed");
        assert_eq!(
            changed(Some(&a), &b),
            vec!["columns.a.type.kind", "columns.b.end"]
        );
        b["columns"]
            .as_array_mut()
            .unwrap()
            .push(json!({ "name": "c" }));
        assert!(changed(Some(&a), &b).contains(&"columns.c".to_string()));
        assert!(changed(None, &b).is_empty());
    }

    #[test]
    fn a_reorder_is_said() {
        let a = json!({ "columns": [ { "name": "a" }, { "name": "b" } ] });
        let b = json!({ "columns": [ { "name": "b" }, { "name": "a" } ] });
        assert_eq!(changed(Some(&a), &b), vec!["columns.order"]);
    }
}

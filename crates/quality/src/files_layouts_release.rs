//! A files source's layouts in a configuration release (decision 0114,
//! amendment of 2026-12-27, ruling 8): one YAML file per series,
//! `catalog/sources/<source>/layouts/<series>.yaml`, each part with its
//! folder, its name pattern and its layout written plainly (values only,
//! no detected/confirmed marks). Imported on apply as a person's save
//! would be (a changed format a new version), exported back from what is
//! saved. Pure: the store and the routes keep and apply them.
//!
//! ```yaml
//! parts:
//!   detalle:
//!     folder: entregas
//!     pattern: "plano_{yyyymmdd}.txt"
//!     layout:
//!       format: {format: fixed_width, line_end: crlf}
//!       encoding: latin1
//!       header: false
//!       columns:
//!         - {name: cuenta, type: {kind: text}, start: 1, end: 10}
//! ```

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::files::valid_folder;
use crate::source::valid_name;

/// A layouts file of the release.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, serde::Serialize)]
pub struct LayoutIn {
    pub source: String,
    pub series: String,
    pub yaml: String,
}

/// One part's layout as the release declares it.
#[derive(Debug, Clone, PartialEq)]
pub struct DeclaredLayout {
    pub source: String,
    pub series: String,
    pub part: String,
    pub folder: String,
    pub pattern: Option<String>,
    pub layout: quality_files::Layout,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct File {
    parts: BTreeMap<String, PartFile>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct PartFile {
    folder: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pattern: Option<String>,
    layout: Value,
}

/// The file's path in the configuration repository.
pub fn path(source: &str, series: &str) -> String {
    format!("catalog/sources/{source}/layouts/{series}.yaml")
}

/// An item's paths in a layout's JSON (`quality_files::Item`).
fn item_keys(at: &[&str]) -> bool {
    matches!(
        at,
        ["encoding"]
            | ["header"]
            | [
                "format",
                "separator" | "quote" | "sheet" | "first_row" | "line_end"
            ]
            | ["columns", "*", "type"]
            | ["format", "records", "*", "fields", "*", "type"]
    )
}

/// `v` with every item at `at` changed by `f`.
fn each_item(v: Value, at: &mut Vec<&'static str>, f: &dyn Fn(Value) -> Value) -> Value {
    if item_keys(at) {
        return f(v);
    }
    match v {
        Value::Object(m) => Value::Object(
            m.into_iter()
                .map(|(k, x)| {
                    let key: &'static str = match k.as_str() {
                        "encoding" => "encoding",
                        "header" => "header",
                        "format" => "format",
                        "separator" => "separator",
                        "quote" => "quote",
                        "sheet" => "sheet",
                        "first_row" => "first_row",
                        "line_end" => "line_end",
                        "columns" => "columns",
                        "type" => "type",
                        "records" => "records",
                        "fields" => "fields",
                        _ => "-",
                    };
                    at.push(key);
                    let x = each_item(x, at, f);
                    at.pop();
                    (k, x)
                })
                .collect(),
        ),
        Value::Array(a) => Value::Array(
            a.into_iter()
                .map(|x| {
                    at.push("*");
                    let x = each_item(x, at, f);
                    at.pop();
                    x
                })
                .collect(),
        ),
        other => other,
    }
}

/// A saved layout's JSON written plainly: each item's value only.
pub fn plain(layout: Value) -> Value {
    each_item(layout, &mut Vec::new(), &|v| match v {
        Value::Object(mut m) if m.contains_key("origin") => {
            m.remove("value").unwrap_or(Value::Null)
        }
        other => other,
    })
}

/// A plain layout's JSON with every item confirmed by `by` at `at`.
pub fn confirmed(layout: Value, by: &str, at: &str) -> Value {
    each_item(
        layout,
        &mut Vec::new(),
        &|v| json!({ "value": v, "origin": "confirmed", "by": by, "at": at }),
    )
}

/// The release's layouts file `l`, each part checked as a person's save
/// is, or why it is refused (`catalog/sources/<s>/layouts/<series>.yaml:
/// <reason>`).
pub fn declare(l: &LayoutIn, by: &str, at: &str) -> Result<Vec<DeclaredLayout>, String> {
    let here = |why: String| format!("{}: {why}", path(&l.source, &l.series));
    if !valid_name(&l.source) || !valid_folder(&l.series) {
        return Err(here("not a source's or a series' name".into()));
    }
    let file: File = serde_saphyr::from_str(&l.yaml).map_err(|_| {
        here("not a layouts file (parts: {name: {folder, pattern, layout}})".into())
    })?;
    if file.parts.is_empty() {
        return Err(here("no part".into()));
    }
    let mut out = Vec::new();
    for (part, p) in file.parts {
        let at_part = |why: &str| here(format!("parts.{part}: {why}"));
        if !valid_folder(&part) || !valid_folder(&p.folder) {
            return Err(at_part("not a part's or a folder's name"));
        }
        let pattern = p.pattern.filter(|x| !x.trim().is_empty());
        if pattern
            .as_deref()
            .is_some_and(|x| quality_files::NamePattern::parse(x).is_none())
        {
            return Err(at_part("pattern: not a name pattern"));
        }
        let layout: quality_files::Layout = serde_json::from_value(confirmed(p.layout, by, at))
            .map_err(|e| at_part(&format!("layout: not a layout ({e})")))?;
        if let Some(code) = crate::files_layouts::invalid(&layout) {
            return Err(at_part(&format!("layout: {code}")));
        }
        out.push(DeclaredLayout {
            source: l.source.clone(),
            series: l.series.clone(),
            part,
            folder: p.folder,
            pattern,
            layout,
        });
    }
    Ok(out)
}

/// A release's layouts, every part confirmed by `configuration:<version>`
/// now (those check_shape refused left out), and their files' paths.
pub fn of_release(version: &str, files: &[LayoutIn]) -> (Vec<DeclaredLayout>, Vec<String>) {
    let at = chrono::Utc::now().to_rfc3339();
    let by = crate::files_layouts_declared::by(version);
    let layouts = files
        .iter()
        .filter_map(|l| declare(l, &by, &at).ok())
        .flatten()
        .collect();
    let paths = files.iter().map(|l| path(&l.source, &l.series)).collect();
    (layouts, paths)
}

/// A series' saved parts written as its release file: `(part, folder,
/// pattern, layout JSON)` each.
pub fn write(parts: &[(String, String, Option<String>, Value)]) -> String {
    let file = File {
        parts: parts
            .iter()
            .map(|(part, folder, pattern, layout)| {
                (
                    part.clone(),
                    PartFile {
                        folder: folder.clone(),
                        pattern: pattern.clone(),
                        layout: plain(layout.clone()),
                    },
                )
            })
            .collect(),
    };
    let body = serde_saphyr::to_string(&file).unwrap_or_default();
    let mut out = String::from(
        "# Formatos de una serie de archivos (decisión 0114). Exportado por la plataforma.\n",
    );
    out.push_str(&body);
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

/// A JSON object's keys sorted (for comparing layouts as written).
pub fn sorted(v: &Value) -> Value {
    match v {
        Value::Object(m) => {
            let mut keys: Vec<&String> = m.keys().collect();
            keys.sort();
            Value::Object(
                keys.into_iter()
                    .map(|k| (k.clone(), sorted(&m[k])))
                    .collect::<Map<_, _>>(),
            )
        }
        Value::Array(a) => Value::Array(a.iter().map(sorted).collect()),
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXED: &str = r#"
parts:
  detalle:
    folder: entregas
    pattern: "plano_{yyyymmdd}.txt"
    layout:
      format: {format: fixed_width, line_end: crlf, records: [
        {name: encabezado, role: header, when: {line: first},
         fields: [{name: total, type: {kind: integer}, start: 1, end: 5}]},
        {name: detalle, role: detail}]}
      encoding: latin1
      header: false
      columns:
        - {name: cuenta, type: {kind: text}, start: 1, end: 4}
        - {name: valor, type: {kind: decimal, point: ",", scale: 2, implied: true}, start: 5, end: 12}
"#;

    fn l(yaml: &str) -> LayoutIn {
        LayoutIn {
            source: "entregas".into(),
            series: "planos".into(),
            yaml: yaml.into(),
        }
    }

    #[test]
    fn a_release_layout_is_read_confirmed_and_written_back_the_same() {
        let got = declare(&l(FIXED), "configuration:0.1.0", "2026-12-27T00:00:00Z").unwrap();
        assert_eq!(got.len(), 1);
        let d = &got[0];
        assert_eq!(
            (d.part.as_str(), d.folder.as_str()),
            ("detalle", "entregas")
        );
        assert!(d.layout.encoding.confirmed() && d.layout.columns[1].ty.confirmed());
        let saved = serde_json::to_value(&d.layout).unwrap();
        let text = write(&[(
            d.part.clone(),
            d.folder.clone(),
            d.pattern.clone(),
            saved.clone(),
        )]);
        assert!(
            !text.contains("origin") && !text.contains("confirmed"),
            "{text}"
        );
        let again = declare(&l(&text), "otro", "2026-12-28T00:00:00Z").unwrap();
        assert_eq!(
            crate::files::layout_fingerprint(&again[0].layout),
            crate::files::layout_fingerprint(&d.layout)
        );
        assert_eq!(again[0].pattern, d.pattern);
        assert_eq!(
            sorted(&plain(saved.clone())),
            sorted(&plain(serde_json::to_value(&again[0].layout).unwrap()))
        );
    }

    #[test]
    fn a_wrong_layouts_file_is_refused_by_path() {
        for bad in [
            "parts: {}\n",
            "nada: 1\n",
            "parts: {detalle: {folder: '../x', layout: {}}}\n",
            "parts: {detalle: {folder: entregas, layout: {encoding: latin1}}}\n",
        ] {
            let e = declare(&l(bad), "a", "b").unwrap_err();
            assert!(
                e.starts_with("catalog/sources/entregas/layouts/planos.yaml"),
                "{e}"
            );
        }
        let mut x = l(FIXED);
        x.source = "Mal Nombre".into();
        assert!(declare(&x, "a", "b").is_err());
    }
}

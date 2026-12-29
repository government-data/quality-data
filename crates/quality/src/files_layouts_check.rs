//! Whether a layout's declarative extension (decision 0114, amendment of
//! 2026-12-27) can be saved as written: fixed-width positions, record
//! types, where each column's text comes from, its steps, date pivots,
//! number options, a workbook's extra sheets and the control totals. Pure;
//! each refusal is one code the layout dialog explains (es/en).

use std::collections::BTreeSet;

use quality_files::{Column, ColumnFrom, ColumnType, Format, Layout, NamePattern, Role, When};

/// The widest line a fixed-width layout reads (characters).
pub const MAX_POSITION: u32 = 10_000;

fn plain(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        && name.len() <= 60
}

fn positions(c: &Column) -> Option<(u32, u32)> {
    match (c.start, c.end) {
        (Some(s), Some(e)) if s >= 1 && e >= s && e <= MAX_POSITION => Some((s, e)),
        _ => None,
    }
}

/// Fields cut by position: each with valid positions, none overlapping.
fn fixed_fields<'a>(fields: impl Iterator<Item = &'a Column>) -> Option<&'static str> {
    let mut spans: Vec<(u32, u32)> = Vec::new();
    for c in fields.filter(|c| c.is_field()) {
        let Some(p) = positions(c) else {
            return Some("layout_positions");
        };
        spans.push(p);
    }
    spans.sort_unstable();
    spans
        .windows(2)
        .any(|w| w[1].0 <= w[0].1)
        .then_some("layout_positions_overlap")
}

fn type_invalid(ty: &ColumnType) -> Option<&'static str> {
    match ty {
        ColumnType::Date {
            format,
            also,
            pivot,
            ..
        } => {
            let short = std::iter::once(format).chain(also).any(|f| f.short_year());
            if pivot.is_some_and(|p| p > 100) || (short && pivot.is_none()) {
                return Some("layout_date_pivot");
            }
            None
        }
        ColumnType::Decimal { scale, percent, .. } => {
            (*percent && *scale < 2).then_some("layout_decimal")
        }
        _ => None,
    }
}

/// A column's source and steps, given the columns before it.
fn column_invalid(c: &Column, earlier: &BTreeSet<&str>, parts: bool) -> Option<&'static str> {
    if let Some(code) = type_invalid(&c.ty.value) {
        return Some(code);
    }
    let from_ok = match &c.from {
        ColumnFrom::Field | ColumnFrom::Constant { .. } => true,
        ColumnFrom::Column { name } => earlier.contains(name.as_str()),
        ColumnFrom::Part => parts,
        ColumnFrom::FileDate { pattern, base_year } => {
            NamePattern::parse_based(pattern, *base_year).is_some_and(|p| p.dated())
                && matches!(c.ty.value, ColumnType::Date { .. })
                && c.steps.is_empty()
        }
        ColumnFrom::Header { .. } => false,
    };
    if !from_ok {
        return Some("layout_from");
    }
    for s in &c.steps {
        if let Some(code) = s.invalid() {
            return Some(code);
        }
        if s.reads().iter().any(|n| !earlier.contains(n.as_str())) {
            return Some("layout_steps");
        }
    }
    None
}

fn columns_invalid(columns: &[Column], parts: bool) -> Option<&'static str> {
    let mut earlier: BTreeSet<&str> = BTreeSet::new();
    for c in columns {
        if let Some(code) = column_invalid(c, &earlier, parts) {
            return Some(code);
        }
        earlier.insert(c.name.as_str());
    }
    None
}

fn records_invalid(layout: &Layout) -> Option<&'static str> {
    let records = layout.records();
    let names: BTreeSet<&str> = records.iter().map(|r| r.name.as_str()).collect();
    if names.len() != records.len() || !records.iter().all(|r| plain(&r.name)) {
        return Some("layout_records");
    }
    let open_details = records
        .iter()
        .filter(|r| r.role == Role::Detail && r.when.is_none())
        .count();
    if open_details > 1 {
        return Some("layout_records");
    }
    for r in records {
        let mut meta: BTreeSet<&str> = BTreeSet::new();
        let metadata = matches!(r.role, Role::Header | Role::Trailer);
        if metadata == r.fields.is_empty() || r.width == Some(0) {
            return Some("layout_records");
        }
        if let Some(When::Slice { start, end, equals }) = &r.when {
            let width = end.checked_sub(*start).map(|w| w + 1);
            if *start == 0 || width != Some(equals.chars().count() as u32) {
                return Some("layout_records");
            }
        }
        if metadata {
            if let Some(code) = fixed_fields(r.fields.iter()) {
                return Some(code);
            }
            if let Some(code) = columns_invalid(&r.fields, true) {
                return Some(code);
            }
            for f in &r.fields {
                if !meta.insert(f.name.as_str()) {
                    return Some("layout_record_fields");
                }
            }
        }
    }
    None
}

/// The fields a control may name: each header's or trailer's field by
/// `<record>.<field>`, and by its name alone when no other record type has
/// one of that name (as layouts saved before named them).
fn control_fields(layout: &Layout) -> BTreeSet<String> {
    let fields: Vec<(&str, &str)> = layout
        .records()
        .iter()
        .filter(|r| matches!(r.role, Role::Header | Role::Trailer))
        .flat_map(|r| r.fields.iter().map(|f| (r.name.as_str(), f.name.as_str())))
        .collect();
    let mut out = BTreeSet::new();
    for (record, field) in &fields {
        out.insert(quality_files::Metadata::key(record, field));
        if fields.iter().filter(|(_, f)| f == field).count() == 1 {
            out.insert((*field).to_string());
        }
    }
    out
}

fn checks_invalid(layout: &Layout) -> Option<&'static str> {
    if layout.checks.is_empty() {
        return None;
    }
    let meta = control_fields(layout);
    let mut names = BTreeSet::new();
    for c in &layout.checks {
        if c.name.trim().is_empty() || !names.insert(c.name.as_str()) {
            return Some("layout_checks");
        }
        let field_ok = match (&c.field, &c.kind) {
            (Some(f), _) => meta.contains(f),
            (None, quality_files::ControlKind::Sequence { .. }) => true,
            (None, _) => false,
        };
        let column = c
            .kind
            .column()
            .map(|n| layout.columns.iter().find(|col| col.name == n));
        let column_ok = match (&c.kind, column) {
            (quality_files::ControlKind::Count { .. }, None) => true,
            (quality_files::ControlKind::Distinct { .. }, Some(Some(_))) => true,
            (quality_files::ControlKind::Sum { .. }, Some(Some(col))) => {
                matches!(
                    col.ty.value,
                    ColumnType::Integer | ColumnType::Decimal { .. }
                )
            }
            (quality_files::ControlKind::Sequence { .. }, Some(Some(col))) => {
                col.ty.value == ColumnType::Integer
            }
            _ => false,
        };
        if !field_ok || !column_ok {
            return Some("layout_checks");
        }
    }
    None
}

/// Why the layout's extension cannot be saved, if it cannot.
#[must_use]
pub fn invalid(layout: &Layout) -> Option<&'static str> {
    let fixed = layout.fixed_width();
    let parts = fixed && !layout.records().is_empty() || layout.sheet().is_some();
    if !fixed
        && layout
            .columns
            .iter()
            .any(|c| c.start.is_some() || c.end.is_some() || c.align.is_some())
    {
        return Some("layout_positions");
    }
    if fixed {
        if layout.header.value {
            return Some("layout_header");
        }
        if let Some(code) = fixed_fields(layout.columns.iter()) {
            return Some(code);
        }
        if let Some(code) = records_invalid(layout) {
            return Some(code);
        }
    }
    if let Format::Sheet { sheet, also, .. } = &layout.format {
        let mut seen = BTreeSet::from([sheet.value.as_str()]);
        if also
            .iter()
            .any(|s| s.trim().is_empty() || !seen.insert(s.as_str()))
        {
            return Some("layout_sheets");
        }
    }
    if layout.field_columns().next().is_none() {
        return Some("layout_columns");
    }
    if let Some(code) = columns_invalid(&layout.columns, parts) {
        return Some(code);
    }
    if layout
        .checks
        .iter()
        .any(|_| !fixed || layout.records().is_empty())
    {
        return Some("layout_checks");
    }
    checks_invalid(layout)
}

/// Every refusal [`invalid`] gives, for the texts' completeness test.
pub const CODES: [&str; 11] = [
    "layout_positions",
    "layout_positions_overlap",
    "layout_date_pivot",
    "layout_decimal",
    "layout_from",
    "layout_steps",
    "layout_records",
    "layout_record_fields",
    "layout_checks",
    "layout_header",
    "layout_sheets",
];

/// Step refusals ([`Step::invalid`]).
pub const STEP_CODES: [&str; 5] = [
    "step_slice",
    "step_split",
    "step_concat",
    "step_map",
    "step_pad_left",
];

#[cfg(test)]
mod tests {
    use super::*;

    fn fixed(from: serde_json::Value, steps: serde_json::Value, of: &str) -> Layout {
        let ty = |v: serde_json::Value| serde_json::json!({ "value": v, "origin": "detected", "confidence": 100 });
        serde_json::from_value(serde_json::json!({
            "format": { "format": "fixed_width", "line_end": ty("crlf".into()),
              "records": [
                { "name": "pie", "role": "trailer", "when": { "line": "last" },
                  "fields": [{ "name": "lineas", "start": 3, "end": 8, "type": ty(serde_json::json!({ "kind": "integer" })) }] },
                { "name": "detalle", "role": "detail" }
              ] },
            "encoding": ty("ISO-8859-1".into()),
            "header": ty(false.into()),
            "columns": [
              { "name": "codigo", "start": 1, "end": 4, "steps": steps,
                "type": ty(serde_json::json!({ "kind": "text", "max_chars": null })) },
              { "name": "fecha_archivo", "from": from,
                "type": ty(serde_json::json!({ "kind": "date", "format": "yyyyMMdd" })) }
            ],
            "checks": [{ "name": "lineas", "field": "pie.lineas", "kind": "count", "of": of }]
        }))
        .unwrap()
    }

    #[test]
    fn a_reduced_year_needs_its_base_and_a_pad_its_width() {
        let dated = |base: serde_json::Value| serde_json::json!({ "file_date": { "pattern": "EP205{yMMdd}", "base_year": base } });
        let pad = serde_json::json!([{ "pad_left": { "width": 6 } }]);
        assert_eq!(
            invalid(&fixed(dated(2020.into()), pad.clone(), "lines")),
            None
        );
        assert_eq!(
            invalid(&fixed(dated(2020.into()), pad.clone(), "detail")),
            None
        );
        assert_eq!(
            invalid(&fixed(dated(serde_json::Value::Null), pad.clone(), "lines")),
            Some("layout_from")
        );
        assert_eq!(
            invalid(&fixed(dated(20.into()), pad, "lines")),
            Some("layout_from")
        );
        let zero = serde_json::json!([{ "pad_left": { "width": 0 } }]);
        assert_eq!(
            invalid(&fixed(dated(2020.into()), zero, "lines")),
            Some("step_pad_left")
        );
    }

    #[test]
    fn every_refusal_has_its_texts() {
        for raw in [
            include_str!("../../../packages/feature-quality/src/locales/es.json"),
            include_str!("../../../packages/feature-quality/src/locales/en.json"),
        ] {
            let v: serde_json::Value = serde_json::from_str(raw).unwrap();
            let refused = &v["files"]["refused"];
            for c in CODES.iter().chain(&STEP_CODES).chain(&[
                "layout_columns",
                "layout_column_names",
                "fixed_width_edit",
            ]) {
                assert!(refused[c].as_str().is_some_and(|t| !t.is_empty()), "{c}");
            }
        }
    }
}

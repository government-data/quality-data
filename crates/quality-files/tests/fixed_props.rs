//! Fixed-width planos (decision 0114, amendment of 2026-12-27, rulings
//! 1–3): synthetic files of a header record and detail lines, Windows-1252
//! and CRLF, implied decimals and `ddmmyyyy` dates, read back field by
//! field; the header's metadata and its control totals checked.

use proptest::prelude::*;
use quality_files::{
    check, convert, render_date, ColumnType, DateFormat, Encoding, FileRef, Layout, Outcome, Plan,
    Value,
};

fn file() -> FileRef {
    FileRef {
        name: "plano_20261130.txt".into(),
        sha256: "ab".into(),
        sheet: None,
    }
}

/// The layout every case reads: header `H`, a count (2–9), the sum of
/// `saldo` (10–24, implied 2) and the cut date (25–32); detail lines of
/// `D` (1), `cuenta` (2–11, zero-padded, leading zeros taken off),
/// `nombre` (12–31, trimmed), `saldo` (32–46, implied 2), `fecha`
/// (47–54, ddmmyyyy) and `oficina`, a slice of `cuenta`.
fn layout() -> Layout {
    serde_json::from_value(serde_json::json!({
        "format": { "format": "fixed_width",
        "line_end": { "value": "crlf", "origin": "detected", "confidence": 100 },
        "records": [
            { "name": "encabezado", "role": "header", "when": { "line": "first" }, "width": 32,
              "fields": [
                { "name": "registros", "start": 2, "end": 9,
                  "type": { "value": { "kind": "integer" }, "origin": "detected", "confidence": 100 } },
                { "name": "total", "start": 10, "end": 24,
                  "type": { "value": { "kind": "decimal", "point": ".", "grouping": null, "scale": 2, "implied": true },
                            "origin": "detected", "confidence": 100 } },
                { "name": "fecha_corte", "start": 25, "end": 32,
                  "type": { "value": { "kind": "date", "format": "dmy_compact" }, "origin": "detected", "confidence": 100 } }
              ] },
            { "name": "detalle", "role": "detail", "when": { "slice": { "start": 1, "end": 1, "equals": "D" } }, "width": 54 }
        ] },
        "encoding": { "value": "windows1252", "origin": "detected", "confidence": 100 },
        "header": { "value": false, "origin": "detected", "confidence": 100 },
        "columns": [
            { "name": "cuenta", "start": 2, "end": 11, "steps": ["strip_zeros"],
              "type": { "value": { "kind": "text", "max_chars": null }, "origin": "detected", "confidence": 100 } },
            { "name": "nombre", "start": 12, "end": 31, "steps": ["trim"],
              "type": { "value": { "kind": "text", "max_chars": null }, "origin": "detected", "confidence": 100 } },
            { "name": "saldo", "start": 32, "end": 46,
              "type": { "value": { "kind": "decimal", "point": ".", "grouping": null, "scale": 2, "implied": true },
                        "origin": "detected", "confidence": 100 } },
            { "name": "fecha", "start": 47, "end": 54,
              "type": { "value": { "kind": "date", "format": "dmy_compact" }, "origin": "detected", "confidence": 100 } },
            { "name": "oficina", "from": { "column": { "name": "cuenta" } }, "steps": [{ "slice": { "start": 1, "end": 3 } }],
              "type": { "value": { "kind": "text", "max_chars": null }, "origin": "detected", "confidence": 100 } }
        ],
        "checks": [
            { "name": "registros", "field": "registros", "kind": "count" },
            { "name": "saldo", "field": "total", "kind": "sum", "column": "saldo" }
        ]
    }))
    .unwrap()
}

#[derive(Debug, Clone)]
struct Detail {
    cuenta: u64,
    nombre: String,
    saldo: i64,
    fecha: i32,
}

fn detail() -> impl Strategy<Value = Detail> {
    (
        1_000_000u64..9_999_999_999,
        "[A-Z][a-zñ]{1,8}( [A-Zá][a-z]{1,6})?",
        0i64..999_999_999_999,
        -7305i32..29_220,
    )
        .prop_map(|(cuenta, nombre, saldo, fecha)| Detail {
            cuenta,
            nombre,
            saldo,
            fecha,
        })
}

fn line(d: &Detail) -> String {
    line_dated(d, &render_date(d.fecha, DateFormat::DmyCompact))
}

fn line_dated(d: &Detail, fecha: &str) -> String {
    format!("D{:010}{:<20}{:015}{fecha}", d.cuenta, d.nombre, d.saldo)
}

fn header(count: usize, total: i64, cut: i32) -> String {
    format!(
        "H{count:08}{total:015}{}",
        render_date(cut, DateFormat::DmyCompact)
    )
}

fn bytes(lines: &[String]) -> Vec<u8> {
    let text: String = lines.iter().map(|l| format!("{l}\r\n")).collect();
    Encoding::Windows1252.encode(&text).unwrap()
}

fn run(
    raw: &[u8],
) -> (
    Vec<Outcome>,
    Vec<quality_files::ControlResult>,
    quality_files::Metadata,
) {
    let l = layout();
    let plan = check(&l, raw).unwrap();
    let f = file();
    let mut c = convert(raw, &l, &plan, &f);
    let out: Vec<Outcome> = c.by_ref().map(Result::unwrap).collect();
    (out, c.controls(), c.metadata().clone())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    /// Every detail line reads back field by field, the header's fields
    /// are the file's metadata and a column on every row, and the control
    /// totals agree.
    #[test]
    fn a_plano_reads_back(rows in prop::collection::vec(detail(), 1..40), cut in -7305i32..29_220) {
        let total: i64 = rows.iter().map(|d| d.saldo).sum();
        let mut lines = vec![header(rows.len(), total, cut)];
        lines.extend(rows.iter().map(line));
        let (out, controls, meta) = run(&bytes(&lines));
        prop_assert_eq!(out.len(), rows.len());
        for (o, d) in out.iter().zip(&rows) {
            let Outcome::Loaded(r) = o else { panic!("{o:?}") };
            prop_assert_eq!(&r.values[0], &Value::Text(d.cuenta.to_string()));
            prop_assert_eq!(&r.values[1], &Value::Text(d.nombre.clone()));
            prop_assert_eq!(&r.values[2], &Value::Decimal { unscaled: i128::from(d.saldo), scale: 2 });
            prop_assert_eq!(&r.values[3], &Value::Date(d.fecha));
            prop_assert_eq!(&r.values[4], &Value::Text(d.cuenta.to_string()[..3].to_string()));
            // The header's fields after the layout's columns.
            prop_assert_eq!(&r.values[5], &Value::Integer(rows.len() as i64));
            prop_assert_eq!(&r.values[7], &Value::Date(cut));
        }
        prop_assert_eq!(meta.values.get("encabezado.fecha_corte"), Some(&Value::Date(cut)));
        // A field named alone, as layouts saved before named it.
        prop_assert_eq!(meta.get("fecha_corte"), Some(&Value::Date(cut)));
        prop_assert!(controls.iter().all(|c| c.ok), "{:?}", controls);
    }

    /// A header whose totals do not match still loads every row; the
    /// controls say which disagree.
    #[test]
    fn a_wrong_total_loads_and_is_found(rows in prop::collection::vec(detail(), 1..20), off in 1i64..1000) {
        let total: i64 = rows.iter().map(|d| d.saldo).sum();
        let mut lines = vec![header(rows.len() + 1, total + off, 0)];
        lines.extend(rows.iter().map(line));
        let (out, controls, _) = run(&bytes(&lines));
        prop_assert!(out.iter().all(|o| matches!(o, Outcome::Loaded(_))));
        prop_assert!(controls.iter().all(|c| !c.ok), "{:?}", controls);
    }

    /// A line that does not read is a reject naming its column: the count
    /// still counts it, the sum does not hold its value.
    #[test]
    fn a_bad_line_is_a_reject(rows in prop::collection::vec(detail(), 2..20), at in 0usize..20) {
        let at = at % rows.len();
        let total: i64 = rows.iter().enumerate().filter(|(i, _)| *i != at).map(|(_, d)| d.saldo).sum();
        let mut lines = vec![header(rows.len(), total, 0)];
        for (i, d) in rows.iter().enumerate() {
            lines.push(if i == at { line_dated(d, "31022026") } else { line(d) });
        }
        let (out, controls, _) = run(&bytes(&lines));
        let Outcome::Rejected(r) = &out[at] else { panic!("{:?}", out[at]) };
        prop_assert_eq!(r.column.as_deref(), Some("fecha"));
        prop_assert_eq!(r.reason, quality_files::RejectReason::ValueNotDate);
        prop_assert!(controls.iter().all(|c| c.ok), "{:?}", controls);
    }

    /// Arbitrary bytes under the layout never panic.
    #[test]
    fn arbitrary_bytes_do_not_panic(raw in prop::collection::vec(any::<u8>(), 0..400)) {
        let l = layout();
        let f = file();
        let plan = Plan::of(&l);
        for o in convert(&raw[..], &l, &plan, &f) {
            let _ = o;
        }
        let _ = check(&l, &raw);
    }
}

#[test]
fn another_width_is_another_plano() {
    let rows = [Detail {
        cuenta: 1_234_567_890,
        nombre: "Ana".into(),
        saldo: 100,
        fecha: 0,
    }];
    let mut lines = vec![header(1, 100, 0)];
    lines.extend(rows.iter().map(|d| format!("{} ", line(d))));
    let got = check(&layout(), &bytes(&lines));
    assert_eq!(
        got.unwrap_err().code,
        quality_files::LayoutCode::FileWidthChanged
    );
    let lf: Vec<u8> = bytes(&[header(1, 100, 0), line(&rows[0])])
        .into_iter()
        .filter(|b| *b != b'\r')
        .collect();
    assert_eq!(check(&layout(), &lf).unwrap_err().item, Some("line_end"));
    // A line no record type takes is a reject, not counted as a detail.
    let mut odd = vec![header(10, 1000, 0)];
    odd.extend((0..10).map(|_| line(&rows[0])));
    odd.push(format!("X{}", &line(&rows[0])[1..]));
    let (out, controls, _) = run(&bytes(&odd));
    assert!(
        matches!(&out[10], Outcome::Rejected(r) if r.reason == quality_files::RejectReason::RowRecordUnknown)
    );
    assert!(controls.iter().all(|c| c.ok), "{controls:?}");
    assert_eq!(
        ColumnType::date(DateFormat::DmyCompact).render(&Value::Date(0)),
        "01011970"
    );
}

#[test]
fn the_preview_is_the_conversion() {
    let rows: Vec<Detail> = (0..3)
        .map(|i| Detail {
            cuenta: 1_000_000_000 + i,
            nombre: "Ana".into(),
            saldo: 100,
            fecha: 0,
        })
        .collect();
    let mut lines = vec![header(3, 999, 0)];
    lines.extend(rows.iter().map(line));
    lines[2] = line_dated(&rows[1], "31022026");
    let p = quality_files::preview(&layout(), &bytes(&lines), &file(), 10, false).unwrap();
    assert_eq!((p.loaded, p.rejected), (2, 1));
    assert_eq!(p.rows[0][0], "1000000000");
    assert_eq!(p.rejects[0].column.as_deref(), Some("fecha"));
    assert_eq!(
        p.metadata.get("encabezado.registros").map(String::as_str),
        Some("3")
    );
    assert!(p.controls.iter().any(|c| c.name == "saldo" && !c.ok));
    assert!(p.controls.iter().any(|c| c.name == "registros" && c.ok));
    assert_eq!(p.columns.len(), 8);
}

/// A plano saved as Latin-1 (never detected: a single-byte file reads as
/// Windows-1252) matches its file and reads its accents back.
#[test]
fn a_latin1_plano_matches() {
    let mut l = layout();
    l.encoding.value = Encoding::Latin1;
    let d = Detail {
        cuenta: 1_234_567,
        nombre: "Peña Ruíz".into(),
        saldo: 1050,
        fecha: 0,
    };
    let raw = Encoding::Latin1
        .encode(&format!("{}\r\n{}\r\n", header(1, 1050, 0), line(&d)))
        .unwrap();
    let plan = check(&l, &raw).expect("a Latin-1 plano matches its layout");
    let f = file();
    let out: Vec<Outcome> = convert(raw.as_slice(), &l, &plan, &f)
        .map(Result::unwrap)
        .collect();
    assert_eq!(out.len(), 1);
    assert!(format!("{:?}", out[0]).contains("Peña Ruíz"));
}

/// A header and a trailer may name a field alike: each is kept under its
/// record type, a column reads the header's, a control names the trailer's.
#[test]
fn a_header_and_a_trailer_field_of_one_name_do_not_collide() {
    let mut v = serde_json::to_value(layout()).unwrap();
    let records = v["format"]["records"].as_array_mut().unwrap();
    let mut trailer = records[0].clone();
    trailer["name"] = "pie".into();
    trailer["role"] = "trailer".into();
    trailer["when"] = serde_json::json!({ "line": "last" });
    records.push(trailer);
    v["checks"] = serde_json::json!([
        { "name": "registros", "field": "pie.registros", "kind": "count" }
    ]);
    let l: Layout = serde_json::from_value(v).unwrap();
    let rows: Vec<Detail> = (0..2)
        .map(|i| Detail {
            cuenta: 1_000_000_000 + i,
            nombre: "Ana".into(),
            saldo: 100,
            fecha: 0,
        })
        .collect();
    let mut lines = vec![header(7, 200, 0)];
    lines.extend(rows.iter().map(line));
    lines.push(header(2, 200, 0));
    let raw = bytes(&lines);
    let plan = check(&l, &raw).unwrap();
    let f = file();
    let mut c = convert(raw.as_slice(), &l, &plan, &f);
    let out: Vec<Outcome> = c.by_ref().map(Result::unwrap).collect();
    let meta = c.metadata().clone();
    assert_eq!(
        meta.values.get("encabezado.registros"),
        Some(&Value::Integer(7))
    );
    assert_eq!(meta.values.get("pie.registros"), Some(&Value::Integer(2)));
    // Two records have it: a bare name says neither.
    assert_eq!(meta.get("registros"), None);
    let Outcome::Loaded(r) = &out[0] else {
        panic!("{:?}", out[0])
    };
    assert_eq!(r.values[5], Value::Integer(7), "the column is the header's");
    assert!(c.controls().iter().all(|x| x.ok), "{:?}", c.controls());
}

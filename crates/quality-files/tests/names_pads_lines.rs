//! A file name's date by pattern letters with a reduced year, the
//! `pad_left` step and a count control over every line (a trailer that
//! counts the whole file): properties against plain oracles.

use chrono::{Datelike, NaiveDate};
use proptest::prelude::*;
use quality_files::steps::apply;
use quality_files::{
    check, convert, file_date, reduced_year, Encoding, FileRef, Layout, NamePattern, Outcome, Step,
};

fn none(_: &str) -> Option<String> {
    None
}

#[test]
fn a_reduced_year_reads_from_its_base() {
    let p = NamePattern::parse_based("EP205{yMMdd}", Some(2020)).unwrap();
    let d = |y, m, d| NaiveDate::from_ymd_opt(y, m, d).unwrap();
    assert_eq!(file_date(Some(&p), "EP20541102"), Some(d(2024, 11, 2)));
    assert_eq!(file_date(Some(&p), "EP20540229"), Some(d(2024, 2, 29)));
    assert_eq!(file_date(Some(&p), "EP20550229"), None, "2025 is not leap");
    assert_eq!(file_date(Some(&p), "EA20541102"), None, "another series");
    assert_eq!(p.name_for(d(2024, 11, 2)), "EP20541102");
    // One digit of year needs a base; two read from 2000 unless given.
    assert!(NamePattern::parse("EP205{yMMdd}").is_none());
    assert!(NamePattern::parse("x_{yyyMMdd}").is_none());
    let yy = NamePattern::parse("x_{yyMMdd}").unwrap();
    assert_eq!(file_date(Some(&yy), "x_991231"), Some(d(2099, 12, 31)));
    let yy = NamePattern::parse_based("x_{yyMMdd}", Some(1950)).unwrap();
    assert_eq!(file_date(Some(&yy), "x_991231"), Some(d(1999, 12, 31)));
    assert_eq!(file_date(Some(&yy), "x_491231"), Some(d(2049, 12, 31)));
    // The pattern letters and the first names read alike.
    for (a, b, name) in [
        ("v_{yyyyMMdd}.csv", "v_{yyyymmdd}.csv", "v_20261219.csv"),
        (
            "v_{yyyy-MM-dd}.csv",
            "v_{yyyy-mm-dd}.csv",
            "v_2026-12-19.csv",
        ),
        ("v_{yyyy-MM}.csv", "v_{yyyy-mm}.csv", "v_2024-02.csv"),
    ] {
        let (a, b) = (
            NamePattern::parse(a).unwrap(),
            NamePattern::parse(b).unwrap(),
        );
        assert_eq!(file_date(Some(&a), name), file_date(Some(&b), name));
        assert!(file_date(Some(&a), name).is_some());
    }
    let dmy = NamePattern::parse("corte_{ddMMyyyy}.txt").unwrap();
    assert_eq!(
        file_date(Some(&dmy), "corte_29022024.txt"),
        Some(d(2024, 2, 29))
    );
    // A letter twice, an unknown letter, no month: refused.
    for bad in [
        "{yyyyMMddyy}",
        "{yyyyMMHH}",
        "{yyyydd}",
        "{MMdd}",
        "{yyyyMMd}",
    ] {
        assert!(NamePattern::parse(bad).is_none(), "{bad}");
    }
}

#[test]
fn pad_left_writes_as_zfill() {
    let pad = |w, c| Step::PadLeft { width: w, fill: c };
    assert_eq!(apply(&pad(4, '0'), "12", &none), Ok("0012".into()));
    assert_eq!(apply(&pad(2, '0'), "123", &none), Ok("123".into()));
    assert_eq!(apply(&pad(3, ' '), "a", &none), Ok("  a".into()));
    assert_eq!(apply(&pad(3, '0'), "", &none), Ok(String::new()));
    assert_eq!(pad(0, '0').invalid(), Some("step_pad_left"));
    assert_eq!(pad(1001, '0').invalid(), Some("step_pad_left"));
    assert_eq!(pad(4, '\n').invalid(), Some("step_pad_left"));
    let s: Step =
        serde_json::from_value(serde_json::json!({ "pad_left": { "width": 4 } })).unwrap();
    assert_eq!(s, pad(4, '0'));
    assert_eq!(
        serde_json::to_value(pad(2, 'x')).unwrap(),
        serde_json::json!({ "pad_left": { "width": 2, "char": "x" } })
    );
}

/// A plano of a `00` header, `01` details and a `99` trailer whose
/// `lineas` counts every line and whose `detalle` counts the details.
fn layout() -> Layout {
    let ty = |v: serde_json::Value| serde_json::json!({ "value": v, "origin": "detected", "confidence": 100 });
    let int = ty(serde_json::json!({ "kind": "integer" }));
    let text = ty(serde_json::json!({ "kind": "text", "max_chars": null }));
    serde_json::from_value(serde_json::json!({
        "format": { "format": "fixed_width",
        "line_end": ty(serde_json::json!("crlf")),
        "records": [
            { "name": "encabezado", "role": "header", "when": { "slice": { "start": 1, "end": 2, "equals": "00" } },
              "fields": [{ "name": "fecha", "start": 3, "end": 10, "type": text }] },
            { "name": "pie", "role": "trailer", "when": { "slice": { "start": 1, "end": 2, "equals": "99" } },
              "fields": [
                { "name": "lineas", "start": 3, "end": 8, "type": int },
                { "name": "detalle", "start": 9, "end": 14, "type": int }
              ] },
            { "name": "detalle", "role": "detail" }
        ] },
        "encoding": ty(serde_json::json!("ISO-8859-1")),
        "header": ty(serde_json::json!(false)),
        "columns": [
            { "name": "tipo", "start": 1, "end": 2, "type": text },
            { "name": "codigo", "start": 3, "end": 8, "steps": ["remove_spaces", { "pad_left": { "width": 6 } }], "type": text }
        ],
        "checks": [
            { "name": "lineas", "field": "pie.lineas", "kind": "count", "of": "lines" },
            { "name": "detalle", "field": "pie.detalle", "kind": "count" }
        ]
    }))
    .unwrap()
}

fn run(lines: &[String]) -> (Vec<Outcome>, Vec<quality_files::ControlResult>) {
    let text: String = lines.iter().map(|l| format!("{l}\r\n")).collect();
    let raw = Encoding::Latin1.encode(&text).unwrap();
    let l = layout();
    let plan = check(&l, &raw).unwrap();
    let f = FileRef {
        name: "Redeban/EA20541102".into(),
        sha256: "ab".into(),
        sheet: None,
    };
    let mut c = convert(raw.as_slice(), &l, &plan, &f);
    let out = c.by_ref().map(Result::unwrap).collect();
    (out, c.controls())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// A name made from a date by a pattern with a reduced year gives that
    /// date back while the date is in the base's window.
    #[test]
    fn a_reduced_name_gives_its_date(base in 1000i32..9900, off in 0i64..3650, width in 1usize..4, which in 0usize..3) {
        let letters = ["y", "yy", "yyy"][width - 1];
        let token = [format!("{letters}MMdd"), format!("dd.MM.{letters}"), format!("{letters}-MM-dd")][which].clone();
        let p = NamePattern::parse_based(&format!("f_{{{token}}}.txt"), Some(base)).unwrap();
        let first = NaiveDate::from_ymd_opt(base, 1, 1).unwrap();
        let date = first + chrono::Days::new(off as u64);
        let window = 10i32.pow(width as u32);
        prop_assume!(date.year() < base + window);
        prop_assert_eq!(file_date(Some(&p), &p.name_for(date)), Some(date));
        prop_assert_eq!(reduced_year(date.year() % window, width, base), date.year());
    }

    /// `pad_left` gives the text, on the left the fill up to the width; a
    /// text that long already is unchanged; never shorter.
    #[test]
    fn pad_left_pads(t in "[0-9a-z ]{0,12}", width in 1u32..20, fill in "[0 x]") {
        let fill = fill.chars().next().unwrap();
        let got = apply(&Step::PadLeft { width, fill }, &t, &none).unwrap();
        let n = t.chars().count();
        if t.is_empty() || n >= width as usize {
            prop_assert_eq!(got, t);
        } else {
            prop_assert_eq!(got.chars().count(), width as usize);
            prop_assert!(got.ends_with(&t));
            prop_assert!(got[..got.len() - t.len()].chars().all(|c| c == fill));
        }
    }

    /// A trailer counting every line agrees with header + details +
    /// trailer, one counting details with the details; a wrong figure
    /// still loads every row and is found.
    #[test]
    fn a_trailer_counts_the_whole_file(n in 0usize..30, off in 0u64..3, codes in prop::collection::vec("[0-9]{1,5}", 30)) {
        let mut lines = vec!["0020241102".to_string()];
        for c in codes.iter().take(n) {
            lines.push(format!("01{c:<6}"));
        }
        let total = n as u64 + 2 + off;
        lines.push(format!("99{total:06}{n:06}"));
        let (out, controls) = run(&lines);
        prop_assert_eq!(out.len(), n);
        for (o, c) in out.iter().zip(&codes) {
            let Outcome::Loaded(r) = o else { panic!("{o:?}") };
            prop_assert_eq!(&r.values[1], &quality_files::Value::Text(format!("{c:0>6}")));
        }
        let by = |k: &str| controls.iter().find(|c| c.name == k).unwrap().ok;
        prop_assert_eq!(by("lineas"), off == 0);
        prop_assert!(by("detalle"));
    }
}

//! Properties of detection, matching and conversion over generated tables.

mod common;

use common::{bytes, bytes_of, lines, table, Table};
use proptest::prelude::*;
use quality_files::{
    check, confidence, convert, detect, detect_with, kind, line_at, split, ColumnType, FileRef,
    Hints, Item, LayoutCode, Outcome, Records, Value, MIXED_CONFIDENCE, TYPE_SHARE,
};

fn file() -> FileRef {
    FileRef {
        name: "f.csv".into(),
        sha256: "00".into(),
        sheet: None,
    }
}

/// What detection must recover: every item's value.
fn same_values(t: &Table, got: &quality_files::Layout) -> Result<(), TestCaseError> {
    prop_assert_eq!(got.encoding.value, t.layout.encoding.value);
    prop_assert_eq!(got.delimiters(), t.layout.delimiters());
    prop_assert_eq!(got.header.value, t.layout.header.value);
    prop_assert_eq!(got.names(), t.layout.names());
    let types: Vec<ColumnType> = got.columns.iter().map(|c| c.ty.value.clone()).collect();
    let want: Vec<ColumnType> = t
        .layout
        .columns
        .iter()
        .map(|c| c.ty.value.clone())
        .collect();
    prop_assert_eq!(types, want);
    Ok(())
}

/// The same table with its header line written (`col_N` names are names).
fn with_header(mut t: Table) -> Table {
    t.layout.header = Item::detected(true, 100);
    t
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// detect(render(layout, rows)) recovers the layout.
    #[test]
    fn detection_recovers_the_layout(t in table()) {
        let got = detect(&bytes(&t)).expect("text");
        same_values(&t, &got)?;
    }

    /// A file written from its layout matches it, every column in place.
    #[test]
    fn matching_is_reflexive(t in table()) {
        let plan = check(&t.layout, &bytes(&t)).expect("matches");
        prop_assert_eq!(plan.positions, (0..t.layout.columns.len()).collect::<Vec<_>>());
        prop_assert!(plan.new_columns.is_empty() && plan.drift.is_empty());
    }

    /// Converting a file written from typed rows gives those rows back, in
    /// order, with lines and offsets that find each record again.
    #[test]
    fn conversion_gives_the_rows_back(t in table()) {
        let raw = bytes(&t);
        let plan = check(&t.layout, &raw).expect("matches");
        let f = file();
        let mut conv = convert(raw.as_slice(), &t.layout, &plan, &f);
        let mut got = Vec::new();
        for o in conv.by_ref() {
            match o.expect("read") {
                Outcome::Loaded(row) => got.push(row),
                Outcome::Rejected(r) => prop_assert!(false, "rejected {:?}", r),
            }
        }
        let tally = conv.tally();
        prop_assert_eq!(tally.read, t.rows.len() as u64);
        prop_assert_eq!(tally.loaded + tally.rejected, tally.read);
        let first = if t.layout.header.value { 2 } else { 1 };
        for (i, (row, want)) in got.iter().zip(&t.rows).enumerate() {
            prop_assert_eq!(&row.values, want);
            prop_assert_eq!(row.at.line, first + i as u64);
            let rec = line_at(&raw, row.at.offset.unwrap(), &t.layout).expect("a record there");
            prop_assert_eq!(rec.line, row.at.line);
            let text = t.layout.encoding.value.decode(&rec.bytes).unwrap();
            let (sep, quote) = t.layout.delimiters();
            let cells: Vec<String> = t.layout.columns.iter().zip(want).map(|(c, v)| c.ty.value.render(v)).collect();
            prop_assert_eq!(split(&text, sep, quote), cells);
        }
    }

    /// Removing one column of a header file is exactly that column gone.
    #[test]
    fn a_removed_column_is_named(t in table(), pick in any::<prop::sample::Index>()) {
        let t = with_header(t);
        let gone = pick.index(t.layout.columns.len());
        let mut lines = lines(&t);
        let (sep, quote) = t.layout.delimiters();
        for l in &mut lines {
            let mut cells = split(l, sep, quote);
            cells.remove(gone);
            *l = common::line(&t.layout, &cells);
        }
        let err = check(&t.layout, &bytes_of(&t.layout, &lines, t.crlf)).unwrap_err();
        prop_assert_eq!(err.code, LayoutCode::SourceColumnGone);
        prop_assert_eq!(err.columns, vec![t.layout.columns[gone].name.clone()]);
    }

    /// Swapping two columns of a header file is a reorder naming both.
    #[test]
    fn swapped_columns_are_a_reorder(t in table(), a in any::<prop::sample::Index>(), b in any::<prop::sample::Index>()) {
        let t = with_header(t);
        let n = t.layout.columns.len();
        let a = a.index(n);
        let b = (a + 1 + b.index(n - 1)) % n;
        let mut lines = lines(&t);
        let (sep, quote) = t.layout.delimiters();
        for l in &mut lines {
            let mut cells = split(l, sep, quote);
            cells.swap(a, b);
            *l = common::line(&t.layout, &cells);
        }
        let err = check(&t.layout, &bytes_of(&t.layout, &lines, t.crlf)).unwrap_err();
        prop_assert_eq!(err.code, LayoutCode::FileColumnsReordered);
        let mut want = vec![t.layout.columns[a.min(b)].name.clone(), t.layout.columns[a.max(b)].name.clone()];
        want.sort();
        let mut got = err.columns.clone();
        got.sort();
        prop_assert!(want.iter().all(|w| got.contains(w)), "{:?} in {:?}", want, got);
    }

    /// A typed column whose values became words is drift, nothing else.
    #[test]
    fn a_retyped_column_is_drift(t in table(), pick in any::<prop::sample::Index>()) {
        let typed: Vec<usize> = (0..t.layout.columns.len()).filter(|i| t.layout.columns[*i].ty.value != ColumnType::TEXT).collect();
        let col = typed[pick.index(typed.len())];
        let mut t2 = t.clone();
        for r in &mut t2.rows {
            r[col] = Value::Text("palabra".into());
        }
        let mut layout = t.layout.clone();
        layout.columns[col].ty = Item::detected(ColumnType::TEXT, 100);
        let written = Table { layout, ..t2 };
        let plan = check(&t.layout, &bytes(&written)).expect("still matches");
        prop_assert_eq!(plan.drift, vec![t.layout.columns[col].name.clone()]);
    }

    /// A file holding only its header line (the first file of a series
    /// before any row) is detected as a header naming every column, all
    /// text; converted under that layout it loads no row.
    #[test]
    fn a_header_alone_names_the_columns(t in table()) {
        let t = with_header(t);
        let header = common::line(&t.layout, &t.layout.names().iter().map(|n| (*n).to_owned()).collect::<Vec<_>>());
        let raw = bytes_of(&t.layout, &[header], t.crlf);
        let got = detect(&raw).expect("text");
        prop_assert!(got.header.value);
        prop_assert_eq!(got.names(), t.layout.names());
        prop_assert!(got.columns.iter().all(|c| c.ty.value == ColumnType::TEXT));
        let plan = check(&got, &raw).expect("matches itself");
        let f = file();
        prop_assert!(convert(raw.as_slice(), &got, &plan, &f).next().is_none());
    }

    /// Switching the header on names the columns from the first record and
    /// types them from the rest; off, they are `col_N` and the first
    /// record is a row. Either way the encoding and separator stay.
    #[test]
    fn the_header_switch_renames_the_columns(t in table()) {
        let t = with_header(t);
        let raw = bytes(&t);
        let on = detect_with(&raw, Hints { header: Some(true), ..Hints::default() }).expect("text");
        prop_assert_eq!(on.names(), t.layout.names());
        let off = detect_with(&raw, Hints { header: Some(false), ..Hints::default() }).expect("text");
        let n = t.layout.columns.len();
        prop_assert_eq!(off.names(), (1..=n).map(|i| format!("col_{i}")).collect::<Vec<_>>());
        prop_assert!(!off.header.value);
        prop_assert_eq!(off.delimiters(), on.delimiters());
        prop_assert_eq!(off.encoding.value, on.encoding.value);
        // And back on again, as detected.
        prop_assert_eq!(on.columns.iter().map(|c| c.ty.value.clone()).collect::<Vec<_>>(),
            detect(&raw).unwrap().columns.iter().map(|c| c.ty.value.clone()).collect::<Vec<_>>());
    }

    /// Delimited text in any encoding the platform reads is never taken
    /// for a binary format at landing.
    #[test]
    fn text_is_never_sniffed_as_binary(t in table()) {
        prop_assert_eq!(quality_files::binary_format(&bytes(&t)), None);
    }

    /// An empty later file (no byte, a BOM, empty lines) matches any
    /// layout and loads no row.
    #[test]
    fn an_empty_file_loads_no_row(t in table(), blank in "(\r?\n){0,3}", bom in any::<bool>()) {
        let enc = t.layout.encoding.value;
        let mut raw = if bom || enc.unit() == 2 { enc.bom().to_vec() } else { Vec::new() };
        raw.extend(enc.encode(&blank).unwrap());
        let plan = check(&t.layout, &raw).expect("matches");
        let f = file();
        let mut conv = convert(raw.as_slice(), &t.layout, &plan, &f);
        prop_assert!(conv.by_ref().next().is_none());
        prop_assert_eq!(conv.tally().loaded, 0);
    }

    /// Records cut from the bytes split into the cells the text parser sees.
    #[test]
    fn records_agree_with_the_text(t in table()) {
        let raw = bytes(&t);
        let (sep, quote) = t.layout.delimiters();
        let recs: Vec<Vec<String>> = Records::new(raw.as_slice(), &t.layout)
            .map(|r| split(&t.layout.encoding.value.decode(&r.unwrap().bytes).unwrap(), sep, quote))
            .collect();
        let text = lines(&t).join("\n");
        prop_assert_eq!(recs, quality_files::records(&text, sep, quote, usize::MAX));
    }
}

/// A detected item's confidence (0 when confirmed).
fn sure<T>(i: &Item<T>) -> u8 {
    match i.origin {
        quality_files::Origin::Detected { confidence } => confidence,
        _ => 0,
    }
}

/// Numbers written as a file writes them: integers, or decimals with `,`.
fn numbers() -> impl Strategy<Value = (bool, Vec<String>)> {
    (
        any::<bool>(),
        prop::collection::vec((1i64..1_000_000, 0u8..100), 10..200),
    )
        .prop_map(|(decimals, v)| {
            let vals = v
                .into_iter()
                .map(|(i, f)| {
                    if decimals {
                        format!("{i},{f:02}")
                    } else {
                        i.to_string()
                    }
                })
                .collect();
            (decimals, vals)
        })
}

/// Words no type reads.
fn bad() -> impl Strategy<Value = String> {
    "[a-zA-Z][a-z -]{0,12}"
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// A numeric column with a few bad values (at most [`TYPE_SHARE`]'s
    /// complement) is still numeric, less sure the more values it leaves
    /// out, below 80 % whenever one is left out; with none, as sure as its
    /// values allow.
    #[test]
    fn a_few_bad_values_keep_a_numeric_column(
        (decimals, mut vals) in numbers(),
        bads in prop::collection::vec(bad(), 0..20),
        at in any::<prop::sample::Index>(),
    ) {
        // k bad of n + k is at most 10 % (TYPE_SHARE 0.9): 9k <= n.
        assert!((TYPE_SHARE - 0.9).abs() < 1e-9);
        let max_bad = vals.len() / 9;
        let bads: Vec<String> = bads.into_iter().take(max_bad).collect();
        for b in &bads {
            vals.insert(at.index(vals.len() + 1), b.clone());
        }
        let refs: Vec<&str> = vals.iter().map(String::as_str).collect();
        let k = kind(&refs);
        if decimals {
            prop_assert!(matches!(k.value, ColumnType::Decimal { point: ',', scale: 2, .. }), "{:?}", k);
        } else {
            prop_assert_eq!(&k.value, &ColumnType::Integer);
        }
        let c = sure(&k);
        if bads.is_empty() {
            prop_assert_eq!(c, 100);
        } else {
            prop_assert!(c <= MIXED_CONFIDENCE, "{} with {} bad of {}", c, bads.len(), vals.len());
            // One more bad value never makes it surer.
            let mut more = refs.clone();
            more.push("otro");
            let k2 = kind(&more);
            if k2.value == k.value {
                prop_assert!(sure(&k2) <= c);
            }
        }
    }

    /// Past [`TYPE_SHARE`] bad values the column is text.
    #[test]
    fn many_bad_values_make_text((_, vals) in numbers(), extra in 0usize..5) {
        let n = vals.len();
        let need = n / 9 + 1 + extra;
        let mut all: Vec<String> = vals;
        all.extend((0..need).map(|i| format!("malo {i}")));
        let refs: Vec<&str> = all.iter().map(String::as_str).collect();
        prop_assert_eq!(kind(&refs).value, ColumnType::TEXT);
    }

    /// Confidence never rises as the share read falls.
    #[test]
    fn confidence_follows_the_share(a in 0.9f64..=1.0, b in 0.9f64..=1.0, n in 1usize..50) {
        let (lo, hi) = (a.min(b), a.max(b));
        prop_assert!(confidence(lo, n) <= confidence(hi, n));
    }
}

/// The VM cycle's file: 20 good rows, one `valor` not a number, one short
/// row. `valor` is a decimal, flagged for review; the bad row becomes a
/// reject when converted.
#[test]
fn a_bad_value_in_the_sample_keeps_the_decimal() {
    let mut raw = b"documento;nombre;valor;fecha\r\n".to_vec();
    for i in 1..=20 {
        raw.extend_from_slice(format!("{i};Ana {i};{},25;18/12/2026\r\n", i + 100).as_bytes());
    }
    raw.extend_from_slice(b"21;Ana;no-es-numero;18/12/2026\r\n22;Luis;3,5\r\n");
    let l = detect(&raw).unwrap();
    let valor = &l.columns[2];
    assert!(
        matches!(
            valor.ty.value,
            ColumnType::Decimal {
                point: ',',
                scale: 2,
                ..
            }
        ),
        "{valor:?}"
    );
    assert!(sure(&valor.ty) < 80, "{valor:?}");
    assert_eq!(l.columns[0].ty.value, ColumnType::Integer);
    assert_eq!(sure(&l.columns[0].ty), 100);
}

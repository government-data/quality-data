//! Properties of detection, matching and conversion over generated tables.

mod common;

use common::{bytes, bytes_of, lines, table, Table};
use proptest::prelude::*;
use quality_files::{
    check, convert, detect, line_at, split, ColumnType, FileRef, Item, LayoutCode, Outcome,
    Records, Value,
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
    let types: Vec<ColumnType> = got.columns.iter().map(|c| c.ty.value).collect();
    let want: Vec<ColumnType> = t.layout.columns.iter().map(|c| c.ty.value).collect();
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

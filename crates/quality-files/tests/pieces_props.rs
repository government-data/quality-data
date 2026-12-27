//! Properties of the pieces: encodings, fields, cell types, and no panic
//! on arbitrary bytes anywhere.

mod common;

use common::{layout, table, typed, value, DAY_1900, DAY_2099};
use proptest::prelude::*;
use quality_files::{
    check, convert, convert_row, date, detect, encoding, join, kind, line_at, split, ColumnType,
    DateFormat, Encoding, FileRef, Outcome, Plan, RawRecord, Records, SAMPLE_BYTES, SEPARATORS,
};

const CP1252_ONLY: &str = "áéíóúñÑ¿¡€ü";

fn file() -> FileRef {
    FileRef {
        name: "f.txt".into(),
        sha256: "ab".into(),
        sheet: None,
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// A BOM wins whatever follows it.
    #[test]
    fn a_bom_wins(rest in prop::collection::vec(any::<u8>(), 0..64), which in 0usize..3) {
        let enc = [Encoding::Utf8Bom, Encoding::Utf16Le, Encoding::Utf16Be][which];
        let mut b = enc.bom().to_vec();
        b.extend(rest);
        prop_assert_eq!(encoding(&b).value, enc);
    }

    /// Any UTF-8 text is UTF-8, even a full sample cut in the middle of a
    /// character.
    #[test]
    fn utf8_cut_anywhere_is_utf8(text in "\\PC{0,40}", cut in any::<prop::sample::Index>()) {
        let b = text.as_bytes();
        prop_assume!(!b.starts_with(&[0xEF, 0xBB, 0xBF]) && !b.starts_with(&[0xFF, 0xFE]) && !b.starts_with(&[0xFE, 0xFF]));
        prop_assert_eq!(encoding(b).value, Encoding::Utf8);
        let mut full = b.to_vec();
        full.extend(std::iter::repeat_n(b'x', SAMPLE_BYTES));
        full.extend(b);
        let n = full.len() - b.len() + if b.is_empty() { 0 } else { cut.index(b.len() + 1) };
        prop_assert_eq!(encoding(&full[..n]).value, Encoding::Utf8);
    }

    /// Windows-1252 text with a byte ≥ 0x80 not forming UTF-8 is told
    /// apart, and decodes back to the text.
    #[test]
    fn windows_1252_is_told_apart(head in "[a-zA-Z0-9 ;]{0,20}", c in prop::sample::select(CP1252_ONLY.chars().collect::<Vec<_>>()), tail in "[a-z ]{0,20}") {
        let text = format!("{head}{c}{tail}");
        let b = Encoding::Windows1252.encode(&text).unwrap();
        prop_assume!(std::str::from_utf8(&b).is_err());
        prop_assert_eq!(encoding(&b).value, Encoding::Windows1252);
        prop_assert_eq!(Encoding::Windows1252.decode(&b), Some(text));
    }

    /// Latin-1: every byte is its own character, both ways; a character
    /// past U+00FF has no place in it.
    #[test]
    fn latin_1_reads_every_byte(bytes in prop::collection::vec(any::<u8>(), 0..64)) {
        let text = Encoding::Latin1.decode(&bytes).unwrap();
        prop_assert_eq!(text.chars().count(), bytes.len());
        prop_assert_eq!(Encoding::Latin1.encode(&text), Some(bytes));
        prop_assert_eq!(Encoding::Latin1.encode("€"), None);
    }

    /// Any cells written with a separator and the quote split back.
    #[test]
    fn split_round_trips(cells in prop::collection::vec("[a-zA-Z0-9 áñ.;,|\t^\"\r\n]{0,8}", 1..10), si in 0usize..5) {
        let sep = Some(SEPARATORS[si]);
        let line = join(&cells, sep, Some('"')).unwrap();
        prop_assert_eq!(split(&line, sep, Some('"')), cells);
    }

    /// Without a quote, cells free of the separator split back.
    #[test]
    fn split_without_quote(cells in prop::collection::vec("[a-z0-9 \"]{0,8}", 1..10)) {
        let line = join(&cells, Some('|'), None).unwrap();
        prop_assert_eq!(split(&line, Some('|'), None), cells);
    }

    /// parse(render(v)) == v for every type.
    #[test]
    fn cells_round_trip(v in typed().prop_flat_map(|t| value(t.clone()).prop_map(move |v| (t.clone(), v)))) {
        let (ty, v) = v;
        prop_assert_eq!(ty.parse(&ty.render(&v)), Ok(v));
    }

    /// A decimal written with a thousands mark reads the same.
    #[test]
    fn grouped_decimals(int in 0u64..999_999_999_999, frac in 0u32..100) {
        let digits = int.to_string();
        let mut grouped = String::new();
        for (i, c) in digits.chars().enumerate() {
            if i > 0 && (digits.len() - i) % 3 == 0 {
                grouped.push('.');
            }
            grouped.push(c);
        }
        let ty = ColumnType::decimal(',', Some('.'), 2);
        let want = i128::from(int) * 100 + i128::from(frac);
        prop_assert_eq!(ty.parse(&format!("{grouped},{frac:02}")), Ok(quality_files::Value::Decimal { unscaled: want, scale: 2 }));
        let vals = [format!("{grouped},{frac:02}"), "1.234,5".to_owned()];
        let refs: Vec<&str> = vals.iter().map(String::as_str).collect();
        let k = kind(&refs).value;
        prop_assert!(matches!(k, ColumnType::Decimal { point: ',', grouping: Some('.'), .. }), "{:?}", k);
    }

    /// dd/mm/yyyy and ISO agree on every date 1900–2099.
    #[test]
    fn date_forms_agree(d in DAY_1900..=DAY_2099) {
        let v = quality_files::Value::Date(d);
        let dmy = ColumnType::date(DateFormat::Dmy).render(&v);
        let iso = ColumnType::date(DateFormat::Iso).render(&v);
        prop_assert_eq!(date(&dmy, DateFormat::Dmy), Some(d));
        prop_assert_eq!(date(&iso, DateFormat::Iso), Some(d));
    }

    /// Numbers with a leading zero are never integers.
    #[test]
    fn leading_zeros_keep_text(vals in prop::collection::vec("0[0-9]{1,6}", 1..20), more in prop::collection::vec("[1-9][0-9]{0,6}", 0..20)) {
        let all: Vec<&str> = vals.iter().chain(&more).map(String::as_str).collect();
        prop_assert_ne!(kind(&all).value, ColumnType::Integer);
    }

    /// No panic on arbitrary bytes: detection, matching, records, lines.
    #[test]
    fn arbitrary_bytes_never_panic(raw in prop::collection::vec(any::<u8>(), 0..400), l in layout(), off in any::<u64>()) {
        let _ = detect(&raw);
        let _ = check(&l, &raw);
        let mut last = None;
        for r in Records::new(raw.as_slice(), &l).with_max_record(128) {
            let Ok(r) = r else { break };
            prop_assert!(last.is_none_or(|o| r.offset > o) && r.offset as usize <= raw.len());
            last = Some(r.offset);
        }
        let _ = line_at(&raw, off % (raw.len() as u64 + 2), &l);
    }

    /// convert_row never panics; a reject names a column the layout has.
    #[test]
    fn convert_row_is_total(bytes in prop::collection::vec(any::<u8>(), 0..200), l in layout(), line in 1u64..1000, offset in any::<u64>()) {
        let plan = Plan::of(&l);
        let rec = RawRecord { line, offset, bytes };
        match convert_row(&l, &plan, &rec, &file()) {
            Outcome::Loaded(row) => {
                prop_assert_eq!(row.values.len(), l.columns.len());
                prop_assert_eq!((row.at.line, row.at.offset), (line, Some(offset)));
            }
            Outcome::Rejected(r) => {
                prop_assert!(r.column.is_none_or(|c| l.names().contains(&c)));
                prop_assert_eq!((r.at.line, r.at.offset), (line, Some(offset)));
            }
        }
    }

    /// loaded + rejected == read, and every record read is one outcome.
    #[test]
    fn every_record_is_loaded_or_rejected(t in table(), junk in prop::collection::vec(prop::collection::vec(any::<u8>(), 0..30), 0..10)) {
        let mut raw = common::bytes(&t);
        let unit = t.layout.encoding.value.unit();
        for j in &junk {
            let mut j = j.clone();
            j.retain(|b| *b != b'\n' && *b != b'"' && *b != 0);
            j.truncate(j.len() / unit * unit);
            raw.extend(j);
            raw.extend(t.layout.encoding.value.encode("\n").unwrap());
        }
        let plan = Plan::of(&t.layout);
        let f = file();
        let mut conv = convert(raw.as_slice(), &t.layout, &plan, &f);
        let outcomes = conv.by_ref().inspect(|o| assert!(o.is_ok())).count() as u64;
        let tally = conv.tally();
        prop_assert_eq!(tally.loaded + tally.rejected, tally.read);
        prop_assert_eq!(outcomes, tally.read);
        prop_assert!(tally.loaded >= t.rows.len() as u64);
    }
}

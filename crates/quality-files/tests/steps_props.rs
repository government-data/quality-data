//! Properties of a column's steps and of the date and number forms
//! (decision 0114, amendment of 2026-12-27, ruling 4), against plain
//! oracles over synthetic text.

use std::collections::BTreeMap;

use proptest::prelude::*;
use quality_files::steps::{apply, run, slice_range};
use quality_files::{century, read_date, render_date, ColumnType, DateFormat, Step, Value};

const DAY_1950: i32 = -7305;
const DAY_2049: i32 = 29_220;

fn none(_: &str) -> Option<String> {
    None
}

fn text() -> impl Strategy<Value = String> {
    "[a-zA-Z0-9 ñá\u{a0}-]{0,24}"
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// A slice is the characters between its positions (1-based, both
    /// included, negative from the end), or out of range: never a panic.
    #[test]
    fn a_slice_is_its_characters(t in text(), start in -30i32..30, end in proptest::option::of(-30i32..30)) {
        let chars: Vec<char> = t.chars().collect();
        let got = apply(&Step::Slice { start, end }, &t, &none);
        let n = chars.len() as i32;
        let at = |p: i32| if p < 0 { n + p + 1 } else { p };
        let (s, e) = (at(start), end.map_or(n, at));
        if t.is_empty() {
            prop_assert_eq!(got, Ok(String::new()));
        } else if s >= 1 && s <= n && e >= s && e <= n {
            let want: String = chars[(s - 1) as usize..e as usize].iter().collect();
            prop_assert_eq!(got, Ok(want));
            prop_assert!(slice_range(chars.len(), start, end).is_some());
        } else {
            prop_assert_eq!(got, Err(quality_files::RejectReason::ValueSliceOutOfRange));
        }
    }

    /// Trimming twice is trimming once; strip zeros leaves no leading zero
    /// but a lone one; removing spaces leaves none.
    #[test]
    fn trims_and_strips(t in text()) {
        let once = apply(&Step::Trim, &t, &none).unwrap();
        prop_assert_eq!(apply(&Step::Trim, &once, &none).unwrap(), once.clone());
        prop_assert!(!once.starts_with(' ') && !once.ends_with(' '));
        let z = apply(&Step::StripZeros, &t, &none).unwrap();
        prop_assert!(z == "0" || !z.starts_with('0'));
        prop_assert_eq!(z.is_empty(), t.is_empty());
        let r = apply(&Step::RemoveSpaces, &t, &none).unwrap();
        let no_space = !r.contains(' ') && !r.contains('\u{a0}');
        prop_assert!(no_space);
    }

    /// Splitting a concatenation gives each piece back.
    #[test]
    fn split_undoes_concat(parts in prop::collection::vec("[a-z0-9]{1,6}", 2..5), pick in 0usize..5) {
        let others: BTreeMap<String, String> = parts[1..]
            .iter()
            .enumerate()
            .map(|(i, p)| (format!("c{i}"), p.clone()))
            .collect();
        let earlier = |n: &str| others.get(n).cloned();
        let columns: Vec<String> = others.keys().cloned().collect();
        let joined = run(
            &[Step::Concat { columns, separator: "|".into() }],
            &parts[0],
            &earlier,
        ).unwrap();
        prop_assert_eq!(joined.clone(), parts.join("|"));
        let index = (pick % parts.len()) as u32 + 1;
        let piece = apply(&Step::Split { separator: "|".into(), index }, &joined, &none);
        prop_assert_eq!(piece, Ok(parts[index as usize - 1].clone()));
        let past = apply(&Step::Split { separator: "|".into(), index: parts.len() as u32 + 1 }, &joined, &none);
        prop_assert_eq!(past, Err(quality_files::RejectReason::ValueSplitMissing));
    }

    /// A map gives its value, its default, or a reject; a constant always
    /// its value.
    #[test]
    fn maps_and_constants(t in "[A-C]{1,2}", default in proptest::option::of("[x-z]{1,3}")) {
        let values = BTreeMap::from([("A".to_string(), "uno".to_string()), ("B".to_string(), "dos".to_string())]);
        let got = apply(&Step::Map { values: values.clone(), default: default.clone() }, &t, &none);
        match (values.get(&t), &default) {
            (Some(v), _) => prop_assert_eq!(got, Ok(v.clone())),
            (None, Some(d)) => prop_assert_eq!(got, Ok(d.clone())),
            (None, None) => prop_assert_eq!(got, Err(quality_files::RejectReason::ValueNotMapped)),
        }
        prop_assert_eq!(apply(&Step::Constant { value: "k".into() }, &t, &none), Ok("k".to_string()));
    }

    /// Every date form reads back what it writes (two-digit years within
    /// their pivot's century).
    #[test]
    fn date_forms_round_trip(d in DAY_1950..=DAY_2049, which in 0usize..8) {
        let f = DateFormat::EVERY[which];
        let text = render_date(d, f);
        let pivot = f.short_year().then_some(50);
        prop_assert_eq!(read_date(&text, f, pivot), Some(d), "{:?} {}", f, text);
        if f.short_year() {
            prop_assert_eq!(read_date(&text, f, None), None);
        }
        let ty = ColumnType::Date { format: f, also: Vec::new(), pivot };
        prop_assert_eq!(ty.parse(&ty.render(&Value::Date(d))), Ok(Value::Date(d)));
    }

    /// A column of several forms reads a date in any of them.
    #[test]
    fn several_forms_in_order(d in DAY_1950..=DAY_2049, which in 0usize..3) {
        let forms = [DateFormat::DmyCompact, DateFormat::Iso, DateFormat::Mdy];
        let ty = ColumnType::Date { format: forms[0], also: forms[1..].to_vec(), pivot: None };
        let text = render_date(d, forms[which]);
        prop_assert_eq!(ty.parse(&text), Ok(Value::Date(d)));
    }

    /// The pivot splits the century.
    #[test]
    fn the_pivot_splits_the_century(yy in 0i32..100, pivot in 0u8..=100) {
        let y = century(yy, pivot);
        prop_assert_eq!(y % 100, yy);
        prop_assert_eq!(y >= 2000, yy < i32::from(pivot));
    }

    /// Implied decimals, a trailing sign and a rate ×100 read back what
    /// they write, zero-padded or not.
    #[test]
    fn decimal_forms_round_trip(
        unscaled in -9_999_999_999i128..9_999_999_999,
        scale in 2u8..6,
        implied in any::<bool>(),
        trailing_sign in any::<bool>(),
        percent in any::<bool>(),
        pad in 0usize..6,
    ) {
        let ty = ColumnType::Decimal { point: ',', grouping: None, scale, implied, trailing_sign, percent };
        let v = Value::Decimal { unscaled, scale };
        let text = ty.render(&v);
        prop_assert_eq!(ty.parse(&text), Ok(v.clone()), "{}", text);
        if implied && unscaled >= 0 {
            let padded = format!("{}{text}", "0".repeat(pad));
            prop_assert_eq!(ty.parse(&padded), Ok(v));
        }
    }
}

#[test]
fn rates_and_implied_decimals_by_example() {
    let rate = ColumnType::Decimal {
        point: ',',
        grouping: None,
        scale: 4,
        implied: false,
        trailing_sign: false,
        percent: true,
    };
    // 12,50 % is 0,1250.
    assert_eq!(
        rate.parse("12,50"),
        Ok(Value::Decimal {
            unscaled: 1250,
            scale: 4
        })
    );
    let implied = ColumnType::Decimal {
        point: '.',
        grouping: None,
        scale: 2,
        implied: true,
        trailing_sign: true,
        percent: false,
    };
    assert_eq!(
        implied.parse("0000012345-"),
        Ok(Value::Decimal {
            unscaled: -12345,
            scale: 2
        })
    );
    assert_eq!(
        implied.parse("12,3"),
        Err(quality_files::RejectReason::ValueNotDecimal)
    );
    let d = ColumnType::date(DateFormat::DmyCompact);
    assert!(matches!(d.parse("31122026"), Ok(Value::Date(_))));
    assert_eq!(
        d.parse("31022026"),
        Err(quality_files::RejectReason::ValueNotDate)
    );
}

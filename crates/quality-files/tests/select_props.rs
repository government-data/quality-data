//! Properties of a file's date and of the files a cut reads.

use std::collections::BTreeSet;

use chrono::{Datelike, NaiveDate, TimeZone, Utc};
use proptest::prelude::*;
use quality_files::{
    dated, file_date, files_for_cut, Arrived, LoadStrategy, Loaded, NamePattern, Pick,
};

fn day(n: i64) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 1, 1).unwrap() + chrono::Days::new(n as u64)
}

/// A series' files: names `f<i>`, dates over 60 days, a few contents
/// shared, arrival order shuffled.
fn files() -> impl Strategy<Value = Vec<Arrived>> {
    prop::collection::vec((0i64..60, 0u8..12, any::<u32>()), 0..25).prop_map(|v| {
        v.into_iter()
            .enumerate()
            .map(|(i, (d, content, seq))| Arrived {
                name: format!("f{i}"),
                sha256: format!(
                    "sha{content}{}",
                    if content < 6 {
                        i.to_string()
                    } else {
                        String::new()
                    }
                ),
                date: day(d),
                seq: u64::from(seq),
            })
            .collect()
    })
}

fn incremental() -> impl Strategy<Value = LoadStrategy> {
    prop_oneof![Just(LoadStrategy::Incremental), Just(LoadStrategy::Upsert)]
}

fn whole() -> impl Strategy<Value = LoadStrategy> {
    prop_oneof![Just(LoadStrategy::Snapshot), Just(LoadStrategy::Replace)]
}

fn loads(pick: &Pick, cut: NaiveDate) -> Vec<Loaded> {
    pick.files
        .iter()
        .map(|p| Loaded {
            name: p.name.clone(),
            sha256: p.sha256.clone(),
            cut,
        })
        .collect()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// A name built from a date by the pattern gives that date back (a
    /// month: its last day).
    #[test]
    fn a_name_gives_its_date(d in 0i64..40_000, which in 0usize..3, pre in "[a-z_]{0,6}", post in "[a-z.]{0,5}") {
        let token = ["{yyyy-mm-dd}", "{yyyymmdd}", "{yyyy-mm}"][which];
        let p = NamePattern::parse(&format!("{pre}{token}{post}")).unwrap();
        let date = NaiveDate::from_ymd_opt(1950, 1, 1).unwrap() + chrono::Days::new(d as u64);
        let want = if which == 2 {
            let first = NaiveDate::from_ymd_opt(date.year(), date.month(), 1).unwrap();
            first.checked_add_months(chrono::Months::new(1)).unwrap().pred_opt().unwrap()
        } else {
            date
        };
        prop_assert_eq!(file_date(Some(&p), &p.name_for(date)), Some(want));
    }

    /// No pattern (or no date in it): the arrival day in the zone.
    #[test]
    fn no_pattern_is_the_arrival_day(secs in 0i64..4_000_000_000, name in "[a-z]{1,8}\\.csv") {
        let at = Utc.timestamp_opt(secs, 0).unwrap();
        let tz = chrono_tz::America::Bogota;
        let want = at.with_timezone(&tz).date_naive();
        prop_assert_eq!(file_date(None, &name), None);
        prop_assert_eq!(dated(None, &name, at, tz), want);
        let plain = NamePattern::parse("*.csv").unwrap();
        prop_assert_eq!(dated(Some(&plain), &name, at, tz), want);
    }

    /// Never a file dated after the cut; snapshot and replace read one at
    /// most, the newest.
    #[test]
    fn whole_reads_the_newest_at_most(f in files(), s in whole(), cut in 0i64..60) {
        let pick = files_for_cut(s, &f, &[], day(cut), None).unwrap();
        prop_assert!(pick.files.len() <= 1);
        let due: Vec<&Arrived> = f.iter().filter(|a| a.date <= day(cut)).collect();
        prop_assert_eq!(pick.files.is_empty(), due.is_empty());
        if let Some(p) = pick.files.first() {
            let a = f.iter().find(|a| a.name == p.name).unwrap();
            prop_assert!(due.iter().all(|d| d.date <= a.date));
        }
    }

    /// Incremental cuts one after another never read a content twice, and
    /// together read every content arrived by the last one.
    #[test]
    fn incremental_cuts_partition_the_files(f in files(), s in incremental(), mut cuts in prop::collection::vec(0i64..60, 1..8)) {
        cuts.sort();
        cuts.dedup();
        let mut loaded = Vec::new();
        let mut read: Vec<String> = Vec::new();
        for c in &cuts {
            let pick = files_for_cut(s, &f, &loaded, day(*c), None).unwrap();
            for p in &pick.files {
                prop_assert!(f.iter().any(|a| a.name == p.name && a.date <= day(*c)));
                read.push(p.sha256.clone());
            }
            loaded.extend(loads(&pick, day(*c)));
        }
        let distinct: BTreeSet<&String> = read.iter().collect();
        prop_assert_eq!(distinct.len(), read.len(), "a content read twice");
        let last = day(*cuts.last().unwrap());
        let arrived: BTreeSet<&String> = f.iter().filter(|a| a.date <= last).map(|a| &a.sha256).collect();
        prop_assert_eq!(distinct, arrived);
    }

    /// Running a cut again (later loads present) picks the same.
    #[test]
    fn a_cut_run_again_picks_the_same(f in files(), s in prop_oneof![incremental(), whole()], a in 0i64..60, b in 0i64..60) {
        let (first, later) = (a.min(b), a.max(b) + 1);
        let pick = files_for_cut(s, &f, &[], day(first), None).unwrap();
        let mut loaded = loads(&pick, day(first));
        let next = files_for_cut(s, &f, &loaded, day(later), None).unwrap();
        loaded.extend(loads(&next, day(later)));
        prop_assert_eq!(files_for_cut(s, &f, &loaded, day(first), None).unwrap(), pick);
    }

    /// With the same loads, a later cut reads at least what an earlier one
    /// reads (incremental), or a file no older (snapshot).
    #[test]
    fn later_cuts_read_no_less(f in files(), a in 0i64..60, b in 0i64..60) {
        let (early, late) = (day(a.min(b)), day(a.max(b)));
        let names = |p: Pick| p.files.into_iter().map(|x| x.name).collect::<BTreeSet<_>>();
        let e = names(files_for_cut(LoadStrategy::Incremental, &f, &[], early, None).unwrap());
        let l = names(files_for_cut(LoadStrategy::Incremental, &f, &[], late, None).unwrap());
        prop_assert!(e.is_subset(&l));
        let date = |p: Pick| p.files.first().and_then(|x| f.iter().find(|a| a.name == x.name)).map(|a| a.date);
        let se = date(files_for_cut(LoadStrategy::Snapshot, &f, &[], early, None).unwrap());
        let sl = date(files_for_cut(LoadStrategy::Snapshot, &f, &[], late, None).unwrap());
        prop_assert!(se <= sl);
    }

    /// A file replaced under its name is read once more, as a correction.
    #[test]
    fn a_replaced_file_is_read_again(f in files(), s in prop_oneof![incremental(), whole()], pick in any::<prop::sample::Index>()) {
        prop_assume!(!f.is_empty());
        let i = pick.index(f.len());
        let cut = day(60);
        let mut f = f;
        let only = vec![f[i].clone()];
        let first = files_for_cut(s, &only, &[], cut, None).unwrap();
        prop_assert_eq!(first.files.len(), 1);
        let loaded = loads(&first, day(59));
        f[i].sha256 = "replaced".into();
        f[i].seq += 1;
        let again = files_for_cut(s, &[f[i].clone()], &loaded, cut, None).unwrap();
        prop_assert_eq!(again.files.len(), 1);
        prop_assert!(again.files[0].correction);
        let later = loads(&again, cut);
        let all: Vec<Loaded> = loaded.into_iter().chain(later).collect();
        let third = files_for_cut(s, &[f[i].clone()], &all, day(61), None).unwrap();
        if matches!(s, LoadStrategy::Incremental | LoadStrategy::Upsert) {
            prop_assert!(third.files.is_empty());
        }
    }
}

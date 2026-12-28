//! Properties of a file's date (provenance only) and of the files a cut
//! loads and reads (by landed order and content, never by date: the
//! user's ruling of 2026-12-21).

use std::collections::BTreeSet;

use chrono::{Datelike, NaiveDate, TimeZone, Utc};
use proptest::prelude::*;
use quality_files::{
    dated, file_date, file_value, files_for_cut, files_read, loads_read, readable_only, reload_due,
    rows_read, Arrived, LoadStrategy, Loaded, NamePattern, Pick, Reload,
};

fn day(n: i64) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 1, 1).unwrap() + chrono::Days::new(n as u64)
}

/// A series' files: names `f<i>` (some landed again under an earlier
/// name), a few contents shared, landed in a shuffled order.
fn files() -> impl Strategy<Value = Vec<Arrived>> {
    prop::collection::vec((0usize..30, 0u8..12, any::<u32>()), 0..25).prop_map(|v| {
        let mut seqs = BTreeSet::new();
        v.into_iter()
            .enumerate()
            .filter(|(_, (_, _, seq))| seqs.insert(*seq))
            .map(|(i, (name, content, seq))| Arrived {
                name: format!("f{}", name.min(i)),
                sha256: format!(
                    "sha{content}{}",
                    if content < 6 {
                        i.to_string()
                    } else {
                        String::new()
                    }
                ),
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
            load: format!("load-{cut}"),
            seq: p.seq,
        })
        .collect()
}

/// Each name's file now: the one landed last.
fn now(f: &[Arrived]) -> Vec<&Arrived> {
    let mut by: std::collections::BTreeMap<&str, &Arrived> = Default::default();
    for a in f {
        let e = by.entry(&a.name).or_insert(a);
        if a.seq > e.seq {
            *e = a;
        }
    }
    by.into_values().collect()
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

    /// Snapshot and replace read the file landed last, whatever its name
    /// says; one at most, none only when nothing landed.
    #[test]
    fn whole_reads_the_file_landed_last(f in files(), s in whole(), cut in 0i64..60) {
        let pick = files_for_cut(s, &f, &[], day(cut), false).unwrap();
        prop_assert_eq!(pick.files.len(), usize::from(!f.is_empty()));
        if let Some(p) = pick.files.first() {
            prop_assert_eq!(Some(p.seq), f.iter().map(|a| a.seq).max());
        }
    }

    /// Incremental cuts one after another never load a name's content it
    /// holds already, and together load every name's current content
    /// landed by the last one (a late file included, content another name
    /// holds too), whatever their names or dates.
    #[test]
    fn incremental_cuts_load_every_file_once(f in files(), s in incremental(), mut cuts in prop::collection::vec(0i64..60, 1..8), split in any::<prop::sample::Index>()) {
        cuts.sort();
        cuts.dedup();
        // Files land in two waves: the second after the first cut.
        let mut sorted = f.clone();
        sorted.sort_by_key(|a| a.seq);
        let first_wave = split.index(sorted.len() + 1);
        let mut loaded: Vec<Loaded> = Vec::new();
        for (n, c) in cuts.iter().enumerate() {
            let landed = if n == 0 { &sorted[..first_wave] } else { &sorted[..] };
            let pick = files_for_cut(s, landed, &loaded, day(*c), false).unwrap();
            let names: BTreeSet<&str> = pick.files.iter().map(|p| p.name.as_str()).collect();
            prop_assert_eq!(names.len(), pick.files.len(), "a name picked twice");
            for p in &pick.files {
                let held = files_read(day(*c), &loaded)
                    .into_iter()
                    .find(|r| r.name == p.name)
                    .map(|r| r.file);
                prop_assert_ne!(held, Some(file_value(&p.sha256, &p.name)), "loaded as it was");
            }
            loaded.extend(loads(&pick, day(*c)));
        }
        if cuts.len() > 1 {
            let last = *cuts.last().unwrap();
            let read: BTreeSet<String> = files_read(day(last), &loaded).into_iter().map(|r| r.file).collect();
            let landed: BTreeSet<String> = now(&f).iter().map(|a| file_value(&a.sha256, &a.name)).collect();
            prop_assert_eq!(read, landed);
        }
    }

    /// Running a cut again (later loads present) picks the same.
    #[test]
    fn a_cut_run_again_picks_the_same(f in files(), s in prop_oneof![incremental(), whole()], a in 0i64..60, b in 0i64..60) {
        let (first, later) = (a.min(b), a.max(b) + 1);
        let pick = files_for_cut(s, &f, &[], day(first), false).unwrap();
        let mut loaded = loads(&pick, day(first));
        let next = files_for_cut(s, &f, &loaded, day(later), false).unwrap();
        loaded.extend(loads(&next, day(later)));
        prop_assert_eq!(files_for_cut(s, &f, &loaded, day(first), false).unwrap(), pick);
    }

    /// A reload loads every file's current content again, once each.
    #[test]
    fn a_reload_loads_every_file(f in files(), s in incremental()) {
        let first = files_for_cut(s, &f, &[], day(1), false).unwrap();
        let loaded = loads(&first, day(1));
        let again = files_for_cut(s, &f, &loaded, day(40), true).unwrap();
        let files: BTreeSet<String> = again.files.iter().map(|p| file_value(&p.sha256, &p.name)).collect();
        prop_assert_eq!(files.len(), again.files.len());
        let landed: BTreeSet<String> = now(&f).iter().map(|a| file_value(&a.sha256, &a.name)).collect();
        prop_assert_eq!(files, landed);
    }

    /// A cut reads every loaded name once, its content loaded last; a file
    /// landed again under its name (`replace=true`) retires exactly that
    /// name's earlier rows once loaded, the others unchanged.
    #[test]
    fn a_replaced_file_retires_exactly_its_own_rows(f in files(), s in incremental(), pick in any::<prop::sample::Index>(), other in any::<prop::sample::Index>(), borrow in any::<bool>()) {
        prop_assume!(!f.is_empty());
        let first = files_for_cut(s, &f, &[], day(1), false).unwrap();
        let loaded = loads(&first, day(1));
        let before = files_read(day(1), &loaded);
        let names: BTreeSet<&str> = before.iter().map(|r| r.name.as_str()).collect();
        prop_assert_eq!(names.len(), before.len());
        prop_assume!(!before.is_empty());
        let victim = before[pick.index(before.len())].clone();
        // The new content: new, or another landed file's (a file is its
        // name: never skipped as a duplicate).
        let donor = &f[other.index(f.len())];
        let new_sha = if borrow && !victim.file.starts_with(&format!("{}/", donor.sha256)) {
            donor.sha256.clone()
        } else {
            "replaced".to_string()
        };
        let mut landed = f.clone();
        let top = landed.iter().map(|a| a.seq).max().unwrap_or(0);
        landed.push(Arrived { name: victim.name.clone(), sha256: new_sha.clone(), seq: top + 1 });
        let second = files_for_cut(s, &landed, &loaded, day(2), false).unwrap();
        prop_assert_eq!(second.files.len(), 1);
        prop_assert!(second.files[0].correction);
        let all: Vec<Loaded> = loaded.iter().cloned().chain(loads(&second, day(2))).collect();
        let after = files_read(day(2), &all);
        prop_assert_eq!(after.len(), before.len());
        for r in &after {
            if r.name == victim.name {
                prop_assert_eq!(&r.file, &file_value(&new_sha, &victim.name));
                prop_assert_eq!(r.cut, day(2));
            } else {
                prop_assert!(before.contains(r));
            }
        }
        // The earlier cut, read again, still reads what it read.
        prop_assert_eq!(&files_read(day(1), &all), &before);
        // Its load is still read (the others' rows), unless it held the
        // replaced file alone.
        let used = loads_read(&after);
        prop_assert_eq!(used.contains(&(day(1), format!("load-{}", day(1)))), before.len() > 1);
    }

    /// With a key, each key's rows come from the file landed last that
    /// holds it, all of that file's rows of the key; without, every row.
    #[test]
    fn the_file_landed_last_wins_a_key(orders in prop::collection::btree_set(0u64..1000, 1..6), rows in prop::collection::vec((0usize..6, 0u8..5), 0..40)) {
        let orders: Vec<u64> = orders.into_iter().collect();
        let reads: Vec<_> = orders.iter().enumerate().map(|(i, o)| quality_files::FileRead {
            cut: day(0), load: "l".into(), name: format!("n{i}"), file: format!("s/n{i}"), order: *o,
        }).collect();
        let rows: Vec<(String, u8)> = rows.into_iter().map(|(f, k)| (format!("s/n{}", f % (orders.len() + 1)), k)).collect();
        let all = rows_read(&reads, &rows, false);
        prop_assert!(all.iter().all(|(f, _)| reads.iter().any(|r| &r.file == f)));
        let keyed = rows_read(&reads, &rows, true);
        let order = |f: &str| reads.iter().find(|r| r.file == f).map(|r| r.order);
        for (f, k) in &all {
            let best = all.iter().filter(|(_, k2)| k2 == k).filter_map(|(f2, _)| order(f2)).max();
            prop_assert_eq!(keyed.iter().any(|(f2, k2)| f2 == f && k2 == k), order(f) == best);
        }
    }

    /// A reload is due on the first cut of a period with earlier loads.
    #[test]
    fn a_reload_is_due_once_a_period(a in 0i64..200, b in 0i64..200) {
        let (early, late) = (day(a.min(b)), day(a.max(b)));
        let l = vec![Loaded { name: "x".into(), sha256: "s".into(), cut: early, load: "l".into(), seq: 1 }];
        prop_assert!(!reload_due(early, Some(Reload::Monthly), &[]));
        prop_assert!(!reload_due(late, None, &l));
        let other_month = (early.year(), early.month()) != (late.year(), late.month());
        prop_assert_eq!(reload_due(late, Some(Reload::Monthly), &l), other_month);
    }
}

/// A name landed again with content it had before (A, then B, then A)
/// is loaded again and read as A: B's rows were the ones read until then.
#[test]
fn content_landed_again_is_loaded_and_read_again() {
    let at = |sha: &str, seq: u64| Arrived {
        name: "f".into(),
        sha256: sha.into(),
        seq,
    };
    for s in [LoadStrategy::Incremental, LoadStrategy::Upsert] {
        let mut landed = vec![at("a", 1)];
        let mut loaded = loads(
            &files_for_cut(s, &landed, &[], day(1), false).unwrap(),
            day(1),
        );
        landed.push(at("b", 2));
        let second = files_for_cut(s, &landed, &loaded, day(2), false).unwrap();
        assert_eq!(second.files.len(), 1);
        loaded.extend(loads(&second, day(2)));
        landed.push(at("a", 3));
        let third = files_for_cut(s, &landed, &loaded, day(3), false).unwrap();
        assert_eq!(third.files.len(), 1, "{s:?}: A is loaded again");
        assert!(third.files[0].correction);
        loaded.extend(loads(&third, day(3)));
        let read = files_read(day(3), &loaded);
        assert_eq!(read.len(), 1);
        assert_eq!(read[0].file, file_value("a", "f"));
        assert_eq!(read[0].cut, day(3));
        // A later cut: nothing new.
        let again = files_for_cut(s, &landed, &loaded, day(4), false).unwrap();
        assert!(again.files.is_empty(), "{s:?}");
    }
}

/// A file replaced with content another landed file holds (the property
/// test's find): the replacement is loaded under its name and the old
/// rows are retired; the other file is untouched.
#[test]
fn a_file_replaced_with_another_file_s_content_is_loaded() {
    let at = |name: &str, sha: &str, seq: u64| Arrived {
        name: name.into(),
        sha256: sha.into(),
        seq,
    };
    for s in [LoadStrategy::Incremental, LoadStrategy::Upsert] {
        let mut landed = vec![at("a.csv", "x", 1), at("b.csv", "y", 2)];
        let mut loaded = loads(
            &files_for_cut(s, &landed, &[], day(1), false).unwrap(),
            day(1),
        );
        landed.push(at("a.csv", "y", 3));
        let second = files_for_cut(s, &landed, &loaded, day(2), false).unwrap();
        assert_eq!(second.files.len(), 1, "{s:?}");
        assert_eq!(second.files[0].name, "a.csv");
        assert!(second.files[0].correction);
        loaded.extend(loads(&second, day(2)));
        let read: Vec<String> = files_read(day(2), &loaded)
            .into_iter()
            .map(|r| r.file)
            .collect();
        assert_eq!(read, [file_value("y", "b.csv"), file_value("y", "a.csv")]);
        // Two names landed at once with one content: both loaded.
        let twins = [at("c.csv", "z", 1), at("d.csv", "z", 2)];
        let pick = files_for_cut(s, &twins, &[], day(1), false).unwrap();
        assert_eq!(pick.files.len(), 2, "{s:?}");
    }
}

/// A file a bucket's lifecycle expired is not a correction (the user's
/// ruling of 2026-12-22): its loaded rows stay read; a gone file never
/// loaded is left out of an incremental pick; a snapshot keeps it (the
/// cut fails `file_gone` rather than read an older file as the table).
#[test]
fn a_gone_file_keeps_its_rows_and_is_never_a_correction() {
    let at = |name: &str, sha: &str, seq: u64| Arrived {
        name: name.into(),
        sha256: sha.into(),
        seq,
    };
    let gone = |p: &quality_files::Picked| p.name == "b.csv" || p.name == "c.csv";
    for s in [LoadStrategy::Incremental, LoadStrategy::Upsert] {
        let landed = vec![at("a.csv", "x", 1), at("b.csv", "y", 2)];
        let first = files_for_cut(s, &landed, &[], day(1), false).unwrap();
        let loaded = loads(&first, day(1));
        // b.csv expired from the bucket, c.csv landed and expired before
        // any cut read it.
        let mut later = landed.clone();
        later.push(at("c.csv", "z", 3));
        let pick = files_for_cut(s, &later, &loaded, day(2), false).unwrap();
        let (kept, left) = readable_only(s, pick, gone);
        assert!(kept.files.is_empty(), "{s:?}");
        assert_eq!(left.len(), 1);
        let read: Vec<String> = files_read(day(2), &loaded)
            .into_iter()
            .map(|r| r.file)
            .collect();
        assert_eq!(read, [file_value("x", "a.csv"), file_value("y", "b.csv")]);
        // A reload leaves the gone one out: its earlier load is still read.
        let reload = files_for_cut(s, &later, &loaded, day(3), true).unwrap();
        let (kept, _) = readable_only(s, reload, gone);
        assert_eq!(kept.files.len(), 1);
        let mut all = loaded.clone();
        all.extend(loads(&kept, day(3)));
        assert_eq!(files_read(day(3), &all).len(), 2);
    }
    let snap = files_for_cut(
        LoadStrategy::Snapshot,
        &[at("b.csv", "y", 2)],
        &[],
        day(1),
        false,
    )
    .unwrap();
    let (kept, left) = readable_only(LoadStrategy::Snapshot, snap, gone);
    assert_eq!((kept.files.len(), left.len()), (1, 0));
}

proptest! {
    /// What `readable_only` keeps is part of the pick and, across loads,
    /// never a file that cannot be read.
    #[test]
    fn readable_only_keeps_a_part_of_the_pick(f in files(), mask in any::<u64>()) {
        for s in [LoadStrategy::Incremental, LoadStrategy::Snapshot] {
            let pick = files_for_cut(s, &f, &[], day(1), false).unwrap();
            let bad = |p: &quality_files::Picked| mask >> (p.seq % 64) & 1 == 1;
            let (kept, left) = readable_only(s, pick.clone(), bad);
            prop_assert_eq!(kept.files.len() + left.len(), pick.files.len());
            for k in &kept.files {
                prop_assert!(pick.files.contains(k));
                if s.across() {
                    prop_assert!(!bad(k));
                }
            }
        }
    }
}

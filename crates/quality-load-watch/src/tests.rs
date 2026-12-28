use proptest::prelude::*;

use super::*;

fn rules() -> Rules {
    Rules::default()
}

/// A baseline after `values`, all judged.
fn after(r: &Rules, values: &[u64]) -> (Baseline, Vec<Verdict>) {
    let mut b = Baseline::default();
    let mut out = Vec::new();
    for &v in values {
        let (nb, verdict) = observe(b, r, v);
        b = nb;
        out.push(verdict);
    }
    (b, out)
}

fn finite_baseline(b: &Baseline) -> bool {
    b.center.is_finite()
        && b.dispersion.is_finite()
        && b.center >= 0.0
        && b.dispersion >= 0.0
        && b.recent.iter().all(|x| x.is_finite())
}

prop_compose! {
    fn any_rules()(
        k in 0.5f64..50.0,
        warm in 1u32..12,
        share in 0.0f64..1.0,
        zero in proptest::option::of(any::<bool>()),
        weekly in any::<bool>(),
    ) -> Rules {
        Rules { enabled: true, sensitivity: k, weekly_seasonality: weekly,
                warmup_runs: warm, min_relative_band: share, zero_is_normal: zero }
    }
}

proptest! {
    #[test]
    fn nothing_is_ever_nan_or_infinite(r in any_rules(), xs in prop::collection::vec(any::<u64>(), 0..60)) {
        let (b, _) = after(&r, &xs);
        prop_assert!(finite_baseline(&b));
        if let Some(band) = b.band(&r) {
            prop_assert!(band.low.is_finite() && band.high.is_finite());
            prop_assert!(band.low >= 0.0 && band.low <= band.high);
        }
    }

    #[test]
    fn the_band_holds_its_center_and_is_symmetric_unless_cut_at_zero(
        r in any_rules(), c in 0.0f64..1e9, d in 0.0f64..1e8,
    ) {
        let band = band_of(c, d, &r);
        prop_assert!(band.low <= c + 1e-6 && c <= band.high + 1e-6);
        let up = band.high - c;
        let down = c - band.low;
        if band.low > 0.0 {
            prop_assert!((up - down).abs() <= 1e-6 * up.max(1.0));
        } else {
            prop_assert!(down <= up + 1e-6);
        }
        prop_assert!(up >= baseline::MIN_ROWS - 1e-9);
        prop_assert!(up + 1e-6 >= r.min_relative_band * c);
    }

    #[test]
    fn a_higher_sensitivity_never_narrows_the_band(
        r in any_rules(), c in 0.0f64..1e9, d in 0.0f64..1e8, more in 0.0f64..10.0,
    ) {
        let wider = Rules { sensitivity: r.sensitivity + more, ..r };
        let (a, b) = (band_of(c, d, &r), band_of(c, d, &wider));
        prop_assert!(b.high + 1e-6 >= a.high && b.low <= a.low + 1e-6);
    }

    #[test]
    fn the_first_loads_only_teach(r in any_rules(), xs in prop::collection::vec(1u64..1_000_000, 1..12)) {
        let n = usize::try_from(r.warmup_runs).unwrap().min(xs.len());
        let (b, verdicts) = after(&r, &xs[..n]);
        prop_assert!(verdicts.iter().all(|v| *v == Verdict::Learning));
        prop_assert_eq!(b.n as usize, n);
    }

    #[test]
    fn the_verdict_is_monotone_in_the_rows(
        r in any_rules(), base in 10u64..100_000, xs in prop::collection::vec(0u64..1_000_000, 2..40),
    ) {
        let r = Rules { zero_is_normal: Some(false), ..r };
        let xs: Vec<u64> = xs.into_iter().filter(|x| *x > 0).collect();
        let (b, _) = after(&r, &[base; 12]);
        let rank = |v: Verdict| match v {
            Verdict::Anomaly(Direction::Down) | Verdict::LevelShift(Direction::Down) => 0,
            Verdict::Anomaly(Direction::Up) | Verdict::LevelShift(Direction::Up) => 2,
            _ => 1,
        };
        let mut sorted = xs.clone();
        sorted.sort_unstable();
        let ranks: Vec<i32> = sorted.iter().map(|x| rank(observe(b.clone(), &r, *x).1)).collect();
        prop_assert!(ranks.windows(2).all(|w| w[0] <= w[1]));
    }

    #[test]
    fn no_row_is_out_of_range_unless_normal(r in any_rules(), xs in prop::collection::vec(1u64..1000, 0..20)) {
        let (b, _) = after(&r, &xs);
        let (_, v) = observe(b, &r, 0);
        if r.zero_normal() {
            prop_assert_eq!(v, Verdict::Empty);
        } else {
            prop_assert_eq!(v, Verdict::Anomaly(Direction::Zero));
        }
    }

    #[test]
    fn an_anomaly_is_not_learned(r in any_rules(), level in 100u64..10_000) {
        let r = Rules { warmup_runs: 3, ..r };
        let (b, _) = after(&r, &[level; 8]);
        let far = level * 1000;
        let (b2, v) = observe(b.clone(), &r, far);
        prop_assert_eq!(v, Verdict::Anomaly(Direction::Up));
        prop_assert_eq!(b2.center, b.center);
        prop_assert_eq!(b2.n, b.n);
    }

    #[test]
    fn three_in_a_row_on_one_side_start_again(r in any_rules(), level in 100u64..10_000) {
        let r = Rules { warmup_runs: 3, ..r };
        let (b, _) = after(&r, &[level; 8]);
        let far = level * 1000;
        let (b, v1) = observe(b, &r, far);
        let (b, v2) = observe(b, &r, far);
        let (b, v3) = observe(b, &r, far);
        prop_assert_eq!(v1, Verdict::Anomaly(Direction::Up));
        prop_assert_eq!(v2, Verdict::Anomaly(Direction::Up));
        prop_assert_eq!(v3, Verdict::LevelShift(Direction::Up));
        #[allow(clippy::cast_precision_loss)]
        let f = far as f64;
        prop_assert!((b.center - f).abs() < 1e-6);
        prop_assert_eq!(b.n, 3);
        // The new level is normal now.
        prop_assert_eq!(observe(b, &r, far).1, Verdict::Normal);
    }

    #[test]
    fn an_accepted_load_moves_the_center_towards_it(level in 100u64..10_000) {
        let r = Rules { warmup_runs: 3, ..rules() };
        let (b, _) = after(&r, &[level; 8]);
        let far = level * 3;
        let (b, v) = observe(b, &r, far);
        prop_assert_eq!(v, Verdict::Anomaly(Direction::Up));
        let before = b.center;
        let b = accept(b, &r, far);
        prop_assert!(b.center > before);
        prop_assert!(b.shift.is_none());
    }

    #[test]
    fn written_settings_read_back(
        k in 0.5f64..50.0, warm in 1u32..100, share in 0.0f64..1.0,
        zero in proptest::option::of(any::<bool>()), weekly in any::<bool>(), on in any::<bool>(),
        mail in any::<bool>(), bell in any::<bool>(),
        rejected in any::<bool>(), duration in any::<bool>(),
        tables in prop::collection::btree_map("[A-Za-z0-9_. \"\\\\-]{1,30}", (proptest::option::of(1u32..100), proptest::option::of(any::<bool>())), 0..4),
    ) {
        let s = Settings {
            rules: Rules { enabled: on, sensitivity: k, weekly_seasonality: weekly,
                           warmup_runs: warm, min_relative_band: share, zero_is_normal: zero },
            notify: Notify { mail, bell },
            measures: Measures { rejected_share: rejected, duration },
            tables: tables.into_iter().filter(|(n, _)| !n.trim().is_empty())
                .map(|(n, (w, z))| (n, Overrides { warmup_runs: w, zero_is_normal: z, ..Overrides::default() }))
                .collect(),
        };
        let back = parse(Some(&write(&s))).unwrap();
        prop_assert_eq!(back, s);
    }
}

prop_compose! {
    fn any_zero_settings()(
        own in proptest::option::of(any::<bool>()),
        table in proptest::option::of(any::<bool>()),
    ) -> Settings {
        let mut s = Settings::default();
        s.rules.zero_is_normal = own;
        s.tables.insert("t".into(), Overrides { zero_is_normal: table, ..Overrides::default() });
        s
    }
}

fn any_series() -> impl Strategy<Value = Series> {
    prop_oneof![Just(Series::Rows), Just(Series::NewFiles)]
}

proptest! {
    #[test]
    fn zero_is_normal_resolves_table_then_source_then_series(
        s in any_zero_settings(), series in any_series(),
    ) {
        let own = s.rules.zero_is_normal;
        let table = s.tables["t"].zero_is_normal;
        let (v, from) = s.zero_of("t", series);
        let want = match (table, own) {
            (Some(t), _) => (t, ZeroFrom::Table),
            (None, Some(o)) => (o, ZeroFrom::Source),
            (None, None) => (series == Series::NewFiles, ZeroFrom::Default),
        };
        prop_assert_eq!((v, from), want);
        prop_assert_eq!(s.rules_of("t", series).zero_is_normal, Some(v));
        // A table without overrides takes the source's or the default.
        let other = s.zero_of("other", series);
        prop_assert_eq!(other.0, own.unwrap_or(series == Series::NewFiles));
    }

    #[test]
    fn an_empty_load_where_zero_is_normal_is_never_learned_nor_judged(
        r in any_rules(), xs in prop::collection::vec(0u64..10_000, 0..30),
    ) {
        let r = Rules { zero_is_normal: Some(true), ..r };
        let mut b = Baseline::default();
        for x in xs {
            let before = b.clone();
            let (nb, v) = observe(b, &r, x);
            if x == 0 {
                prop_assert_eq!(v, Verdict::Empty);
                prop_assert_eq!(&nb, &before);
            } else {
                prop_assert!(v != Verdict::Empty);
            }
            b = nb;
        }
    }

    #[test]
    fn empty_loads_leave_the_verdicts_of_the_others_as_without_them(
        r in any_rules(), xs in prop::collection::vec(0u64..10_000, 0..30),
    ) {
        let r = Rules { zero_is_normal: Some(true), ..r };
        let (b1, v1) = after(&r, &xs);
        let rows: Vec<u64> = xs.iter().copied().filter(|x| *x > 0).collect();
        let (b2, v2) = after(&r, &rows);
        let v1: Vec<Verdict> = v1.into_iter().filter(|v| *v != Verdict::Empty).collect();
        prop_assert_eq!(v1, v2);
        prop_assert_eq!(b1, b2);
    }
}

#[test]
fn a_files_set_of_new_files_takes_no_new_file_as_normal() {
    let s = Settings::default();
    let files = s.rules_of("ventas", Series::NewFiles);
    let table = s.rules_of("ventas", Series::Rows);
    // While learning and once settled.
    assert_eq!(observe(Baseline::default(), &files, 0).1, Verdict::Empty);
    assert_eq!(
        observe(Baseline::default(), &table, 0).1,
        Verdict::Anomaly(Direction::Zero)
    );
    let (b, _) = after(&files, &[1000; 6]);
    assert_eq!(observe(b.clone(), &files, 0), (b.clone(), Verdict::Empty));
    assert_eq!(observe(b, &table, 0).1, Verdict::Anomaly(Direction::Zero));
    // An explicit setting wins.
    let s = parse(Some("monitoring:\n  zero_is_normal: false\n")).unwrap();
    assert_eq!(
        s.rules_of("ventas", Series::NewFiles).zero_is_normal,
        Some(false)
    );
}

#[test]
fn an_unset_zero_is_not_written() {
    let doc = write(&Settings::default());
    assert!(!doc.contains("zero_is_normal"), "{doc}");
    assert_eq!(parse(Some(&doc)).unwrap(), Settings::default());
}

#[test]
fn defaults_without_a_section() {
    assert_eq!(parse(None).unwrap(), Settings::default());
    assert_eq!(parse(Some("")).unwrap(), Settings::default());
    assert_eq!(parse(Some("monitoring:\n")).unwrap(), Settings::default());
}

#[test]
fn a_share_reads_as_a_number_or_a_percentage() {
    let s = parse(Some("monitoring:\n  min_relative_band: \"15%\"\n")).unwrap();
    assert!((s.rules.min_relative_band - 0.15).abs() < 1e-12);
    let s = parse(Some("monitoring:\n  min_relative_band: 0.2\n")).unwrap();
    assert!((s.rules.min_relative_band - 0.2).abs() < 1e-12);
}

#[test]
fn a_table_overrides_the_source() {
    let s = parse(Some(
        "monitoring:\n  sensitivity: 4\n  tables:\n    DMTransaccional.dbo.DetalladoOperaciones:\n      zero_is_normal: true\n      sensitivity: 6\n",
    ))
    .unwrap();
    let t = s.rules_of("DMTransaccional.dbo.DetalladoOperaciones", Series::Rows);
    assert_eq!(t.zero_is_normal, Some(true));
    assert!((t.sensitivity - 6.0).abs() < 1e-12);
    assert!((s.rules_of("other", Series::Rows).sensitivity - 4.0).abs() < 1e-12);
}

#[test]
fn wrong_values_are_refused_by_field() {
    for (yaml, field) in [
        ("monitoring:\n  sensitivity: 0\n", "sensitivity"),
        ("monitoring:\n  warmup_runs: 0\n", "warmup_runs"),
        ("monitoring:\n  min_relative_band: 2\n", "min_relative_band"),
        ("monitoring:\n  colour: red\n", "monitoring"),
        (
            "monitoring:\n  tables:\n    t:\n      sensitivity: 99\n",
            "tables.t.sensitivity",
        ),
    ] {
        let e = parse(Some(yaml)).unwrap_err();
        assert!(e.contains(field), "{yaml}: {e}");
    }
}

#[test]
fn a_seasonal_series_has_a_slot_per_weekday() {
    let r = Rules {
        weekly_seasonality: true,
        ..rules()
    };
    assert_eq!(slot(&r, 1), "mon");
    assert_eq!(slot(&r, 7), "sun");
    assert_eq!(slot(&rules(), 3), "all");
}

#[test]
fn an_off_series_is_not_judged() {
    let r = Rules {
        enabled: false,
        ..rules()
    };
    let (b, v) = observe(Baseline::default(), &r, 0);
    assert_eq!(v, Verdict::Off);
    assert_eq!(b, Baseline::default());
}

#[test]
fn a_constant_series_alerts_beyond_its_minimum_share() {
    let r = rules();
    let (b, _) = after(&r, &[1000; 10]);
    assert_eq!(observe(b.clone(), &r, 1090).1, Verdict::Normal);
    assert_eq!(
        observe(b.clone(), &r, 1150).1,
        Verdict::Anomaly(Direction::Up)
    );
    assert_eq!(observe(b, &r, 500).1, Verdict::Anomaly(Direction::Down));
}

proptest! {
    #[test]
    fn a_measure_is_never_out_of_range_downwards_and_stays_finite(
        r in any_rules(), xs in prop::collection::vec(0.0f64..1e7, 0..40), m in prop_oneof![Just(Measure::RejectedShare), Just(Measure::Duration)],
    ) {
        let mut b = Baseline::default();
        for x in xs {
            let (nb, v) = observe_measure(b, &r, m, x);
            prop_assert!(!matches!(v.direction(), Some(Direction::Down | Direction::Zero)));
            b = nb;
            prop_assert!(finite_baseline(&b));
        }
    }
}

#[test]
fn a_rise_of_rejects_or_of_duration_is_out_of_range() {
    let r = rules();
    let mut b = Baseline::default();
    for _ in 0..6 {
        b = observe_measure(b, &r, Measure::RejectedShare, 0.0).0;
    }
    // Within two points: normal; past them, a rise.
    assert_eq!(
        observe_measure(b.clone(), &r, Measure::RejectedShare, 0.015).1,
        Verdict::Normal
    );
    assert_eq!(
        observe_measure(b, &r, Measure::RejectedShare, 0.30).1,
        Verdict::Anomaly(Direction::Up)
    );
    let mut d = Baseline::default();
    for ms in [600_000.0, 620_000.0, 590_000.0, 610_000.0, 605_000.0] {
        d = observe_measure(d, &r, Measure::Duration, ms).0;
    }
    assert_eq!(
        observe_measure(d.clone(), &r, Measure::Duration, 300_000.0).1,
        Verdict::Normal
    );
    assert_eq!(
        observe_measure(d, &r, Measure::Duration, 2_400_000.0).1,
        Verdict::Anomaly(Direction::Up)
    );
}

#[test]
fn measures_are_written_only_when_one_is_off() {
    let s = Settings::default();
    assert!(!write(&s).contains("measures"));
    let off = Settings {
        measures: Measures {
            rejected_share: true,
            duration: false,
        },
        ..Settings::default()
    };
    let text = write(&off);
    assert!(
        text.contains("  measures:\n    rejected_share: true\n    duration: false\n"),
        "{text}"
    );
    assert_eq!(parse(Some(&text)).unwrap(), off);
}

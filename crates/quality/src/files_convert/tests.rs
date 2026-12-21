use super::*;

fn mapping(load: &str) -> Mapping {
    Mapping::parse(&format!(
        "dataset: movs\nsource: movs\nfrom: {{ source: archivos, table: movs.movs, \
         window: {{ field: Fecha, days: 30 }}{load} }}\nfields:\n  \
         Fecha: {{ column: fecha, type: date }}\n"
    ))
    .unwrap()
}

fn day(s: &str) -> NaiveDate {
    s.parse().unwrap()
}

fn landing(name: &str, sha: char, seq: i64) -> Landing {
    Landing {
        name: name.into(),
        sha256: sha.to_string().repeat(64),
        seq,
        landed_at: "2026-12-20T03:00:00Z".parse().unwrap(),
    }
}

#[test]
fn the_pattern_dates_the_files_and_leaves_others_out() {
    let landed = [
        landing("movs_2026-12-18.csv", 'a', 1),
        landing("otra.csv", 'b', 2),
        landing("movs_2026-12-19.csv", 'c', 3),
    ];
    let a = arrived(Some("movs_{yyyy-mm-dd}.csv"), &landed, Tz::UTC);
    let dates: Vec<_> = a.iter().map(|f| (f.name.as_str(), f.date)).collect();
    assert_eq!(
        dates,
        [
            ("movs_2026-12-18.csv", day("2026-12-18")),
            ("movs_2026-12-19.csv", day("2026-12-19"))
        ]
    );
    // No pattern: every file, dated by its arrival in the platform's zone.
    let all = arrived(None, &landed, chrono_tz::America::Bogota);
    assert_eq!(all.len(), 3);
    assert!(all.iter().all(|f| f.date == day("2026-12-19")));
}

#[test]
fn a_snapshot_reads_the_newest_and_fails_when_none_arrived() {
    let landed = [
        landing("movs_2026-12-18.csv", 'a', 1),
        landing("movs_2026-12-19.csv", 'c', 2),
    ];
    let a = arrived(Some("movs_{yyyy-mm-dd}.csv"), &landed, Tz::UTC);
    let snap = mapping("");
    let pick = choose(&snap, &a, &[], day("2026-12-20")).unwrap();
    assert_eq!(pick.files.len(), 1);
    assert_eq!(pick.files[0].name, "movs_2026-12-19.csv");
    let none = choose(&snap, &a, &[], day("2026-12-17")).unwrap_err();
    assert_eq!(none.class, "file_not_arrived");
}

#[test]
fn an_incremental_cut_reads_what_earlier_cuts_did_not() {
    let landed = [
        landing("movs_2026-12-18.csv", 'a', 1),
        landing("movs_2026-12-19.csv", 'c', 2),
    ];
    let a = arrived(Some("movs_{yyyy-mm-dd}.csv"), &landed, Tz::UTC);
    let inc = mapping(", load: { strategy: incremental }");
    let loaded = [Loaded {
        name: "movs_2026-12-18.csv".into(),
        sha256: "a".repeat(64),
        cut: day("2026-12-19"),
    }];
    let pick = choose(&inc, &a, &loaded, day("2026-12-20")).unwrap();
    let names: Vec<_> = pick.files.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["movs_2026-12-19.csv"]);
    // Nothing new is no failure: the cut loads no row.
    let again = [
        loaded[0].clone(),
        Loaded {
            name: "movs_2026-12-19.csv".into(),
            sha256: "c".repeat(64),
            cut: day("2026-12-20"),
        },
    ];
    assert!(choose(&inc, &a, &again, day("2026-12-21"))
        .unwrap()
        .files
        .is_empty());
    assert_eq!(
        window_first(&inc, day("2026-12-20")),
        Some(day("2026-11-20"))
    );
}

#[test]
fn a_mismatch_names_its_columns_only() {
    let m = quality_files::check(
        &quality_files::detect(b"a;b;c\n1;2;3\n4;5;6\n").unwrap(),
        b"a;c\n1;3\n",
    )
    .unwrap_err();
    let f = mismatch("movs.csv", &m);
    assert_eq!(f.class, "source_column_gone");
    assert_eq!(f.message, "file movs.csv: source_column_gone: b");
}

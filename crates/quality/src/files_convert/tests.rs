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
        gone: false,
    }
}

#[test]
fn the_pattern_groups_the_files_and_never_dates_them() {
    let landed = [
        landing("movs_2026-12-18.csv", 'a', 1),
        landing("otra.csv", 'b', 2),
        landing("movs_2026-12-19.csv", 'c', 3),
    ];
    let a = arrived(Some("movs_{yyyy-mm-dd}.csv"), &landed);
    let names: Vec<_> = a.iter().map(|f| (f.name.as_str(), f.seq)).collect();
    assert_eq!(
        names,
        [("movs_2026-12-18.csv", 1), ("movs_2026-12-19.csv", 3)]
    );
    // No pattern: every file of the folder.
    assert_eq!(arrived(None, &landed).len(), 3);
}

#[test]
fn a_snapshot_reads_the_file_landed_last_and_fails_when_none_landed() {
    // The file named for the 19th landed first: the one landed last wins.
    let landed = [
        landing("movs_2026-12-19.csv", 'c', 1),
        landing("movs_2026-12-18.csv", 'a', 2),
    ];
    let a = arrived(Some("movs_{yyyy-mm-dd}.csv"), &landed);
    let snap = mapping("");
    let pick = choose(&snap, &a, &[], day("2026-12-01")).unwrap();
    assert_eq!(pick.files.len(), 1);
    assert_eq!(pick.files[0].name, "movs_2026-12-18.csv");
    let none = choose(&snap, &[], &[], day("2026-12-17")).unwrap_err();
    assert_eq!(none.class, "file_not_arrived");
}

fn loaded(name: &str, sha: char, cut: &str, seq: u64) -> Loaded {
    Loaded {
        name: name.into(),
        sha256: sha.to_string().repeat(64),
        cut: day(cut),
        load: format!("load-{cut}"),
        seq,
    }
}

#[test]
fn an_incremental_cut_loads_what_earlier_cuts_did_not_whatever_its_date() {
    let landed = [
        landing("movs_2026-12-18.csv", 'a', 1),
        landing("movs_2026-12-25.csv", 'c', 2),
        landing("movs_2026-11-02.csv", 'd', 3),
    ];
    let a = arrived(Some("movs_{yyyy-mm-dd}.csv"), &landed);
    let inc = mapping(", load: { strategy: incremental }");
    let first = [loaded("movs_2026-12-18.csv", 'a', "2026-12-19", 1)];
    let pick = choose(&inc, &a, &first, day("2026-12-20")).unwrap();
    let names: Vec<_> = pick.files.iter().map(|f| f.name.as_str()).collect();
    // A file named for a later day and a late one named for an earlier.
    assert_eq!(names, ["movs_2026-12-25.csv", "movs_2026-11-02.csv"]);
    // Nothing new is no failure: the cut loads no row.
    let all = [
        first[0].clone(),
        loaded("movs_2026-12-25.csv", 'c', "2026-12-20", 2),
        loaded("movs_2026-11-02.csv", 'd', "2026-12-20", 3),
    ];
    assert!(choose(&inc, &a, &all, day("2026-12-21"))
        .unwrap()
        .files
        .is_empty());
    // A monthly reload's first cut of a month loads every file again.
    let monthly = mapping(", load: { strategy: incremental, reload: { every: monthly } }");
    assert_eq!(
        choose(&monthly, &a, &all, day("2027-01-04"))
            .unwrap()
            .files
            .len(),
        3
    );
    assert!(choose(&monthly, &a, &all, day("2026-12-21"))
        .unwrap()
        .files
        .is_empty());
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

//! An incremental load on Trino (decision 0109), as tier B runs it
//! (`tools/verify/trino_tier_b.sh` with this binary): two cuts of one
//! synthetic dataset, the second reading only the days since the first
//! less its overlap, a late row inside the overlap and one before it. The
//! second cut's window, read across both loads, holds each row once; its
//! evaluation counts them. Skipped unless `QD_TIER_B_URL` is set.

mod stand_in;

use std::collections::BTreeMap;

use chrono::NaiveDate;
use quality::layers::{SilverDerivation, SourceClass};
use quality::load_window::{next_range, pieces, Loaded};
use quality::mapping::Mapping;
use quality_jobs::{
    evaluate, extract, prepare, EvaluateInput, ExtractInput, Job, PrepareInput, Window,
};
use quality_rules::check::compile;
use quality_rules::sql::Tables;
use quality_rules_trino::{self as trino, Accepted, Cut, Piece, Pinned, SourceWindow, TablePath};
use serde_json::json;
use stand_in::runner::{rows, run_bundle, url};

const ADMIN: &str = "qd-quality";
const FIRST: &str = "0b9c6a1e-0000-4000-8000-0000000001b1";
const SECOND: &str = "0b9c6a1e-0000-4000-8000-0000000001b2";
const THIRD: &str = "0b9c6a1e-0000-4000-8000-0000000001b3";

const MAPPING: &str = "dataset: tx
source: tx
from: { source: ops, table: ops.tx, window: { field: Day, days: 10 }, \
load: { strategy: incremental, overlap_days: 2 } }
key: [Id]
fields:
  Id: { column: id, type: text }
  Day: { column: fecha, type: date }
  Amount: { column: valor, type: number }
";

const RULES: &str = "dataset: tx
rules:
  - { id: A1, field: Amount, check: required, severity: major, alert: a }
";

fn lake(ns: &str) -> TablePath {
    TablePath {
        catalog: "lake".into(),
        namespace: ns.into(),
        table: "tx".into(),
    }
}

fn job<'a>(run: &'a str, kind: &'a str, cut: Option<&'a str>, run_seq: Option<i64>) -> Job<'a> {
    Job {
        run,
        kind,
        dataset: Some("tx"),
        cut,
        attempt: 1,
        run_seq,
        catalog_commit: Some("c0ffee"),
    }
}

fn day(d: &str) -> NaiveDate {
    d.parse().unwrap()
}

fn listed() -> Vec<(String, String)> {
    [("id", "bigint"), ("fecha", "date"), ("valor", "double")]
        .iter()
        .map(|(n, t)| ((*n).into(), (*t).into()))
        .collect()
}

/// One transaction a day from 2026-11-20 to 2026-11-29, ids 1 to 10.
async fn setup(base: &str) {
    for s in trino::install() {
        rows(base, ADMIN, &s.sql).await;
    }
    let days: Vec<String> = (0..10)
        .map(|i| {
            format!(
                "({}, DATE '2026-11-20' + INTERVAL '{i}' DAY, {}e0)",
                i + 1,
                i + 1
            )
        })
        .collect();
    for sql in [
        "INSERT INTO lake.quality_secrets.findings_key VALUES (X'00112233445566778899aabbccddeeff')"
            .to_string(),
        "CREATE SCHEMA lake.tx_bronze".into(),
        "CREATE SCHEMA lake.tx_silver".into(),
        "CREATE SCHEMA memory.ops".into(),
        "CREATE TABLE memory.ops.tx (id bigint, fecha date, valor double)".into(),
        format!("INSERT INTO memory.ops.tx VALUES {}", days.join(", ")),
    ] {
        rows(base, ADMIN, &sql).await;
    }
}

/// Extract and derive `cut` as load `run`, reading the `days` before it.
async fn load(base: &str, mapping: &Mapping, run: &str, cut: &str, days: u32) {
    load_also(base, mapping, run, cut, days, &[]).await;
}

/// [`load`] reading `also` too: days a fingerprint found changed.
async fn load_also(
    base: &str,
    mapping: &Mapping,
    run: &str,
    cut: &str,
    days: u32,
    also: &[(Cut, Cut)],
) {
    let listed = listed();
    let input = ExtractInput {
        source: TablePath {
            catalog: "memory".into(),
            namespace: "ops".into(),
            table: "tx".into(),
        },
        bronze: lake("tx_bronze"),
        columns: &listed,
        split: None,
        window: Some(SourceWindow {
            column: "fecha",
            days,
            also,
        }),
        changes: None,
        counted: None,
    };
    let x = extract(&job(run, "extract", Some(cut), None), &input).unwrap();
    run_bundle(base, &x, "job_extract_tx", "job_report_tx")
        .await
        .unwrap();
    let snapshot = rows(
        base,
        ADMIN,
        &trino::current_snapshot(&lake("tx_bronze")).unwrap(),
    )
    .await[0][0]
        .as_i64()
        .unwrap();
    let c = Cut::parse(cut).unwrap();
    let digest = SilverDerivation::of(mapping, |_| SourceClass::Other).digest();
    let derive = trino::derive_silver(
        &lake("tx_silver"),
        mapping,
        (
            &Pinned {
                table: lake("tx_bronze"),
                snapshot,
            },
            &Accepted::load(&c, Some(run)),
        ),
        run,
        &digest,
        |_| SourceClass::Other,
    )
    .unwrap();
    rows(base, "job_extract_tx", &derive.sql).await;
}

fn trino_pieces(p: &[Loaded]) -> Vec<Piece> {
    let c = |d: NaiveDate| Cut::parse(&d.format("%Y-%m-%d").to_string()).unwrap();
    p.iter()
        .map(|l| Piece {
            cut: c(l.cut),
            load: l.load.clone(),
            first: c(l.first),
            until: c(l.until),
        })
        .collect()
}

#[tokio::test]
#[allow(clippy::too_many_lines)] // one scenario, three cuts
async fn an_incremental_cut_reads_its_days_and_its_window_holds_each_row_once() {
    let Some(base) = url() else { return };
    setup(&base).await;
    let mapping = Mapping::parse(MAPPING).unwrap();
    let inc = mapping.incremental().unwrap();
    let listed = listed();
    let p = prepare(
        &job(
            "0b9c6a1e-0000-4000-8000-0000000001a1",
            "prepare",
            None,
            None,
        ),
        &PrepareInput {
            mapping: &mapping,
            bronze: lake("tx_bronze"),
            silver: Some(lake("tx_silver")),
            source_columns: &listed,
        },
    )
    .unwrap();
    run_bundle(&base, &p, "job_maint_tx", "job_report_tx")
        .await
        .unwrap();

    // The first cut reads its whole window.
    let (first, until) = next_range(day("2026-11-30"), &inc, &[]);
    assert_eq!((first, until), (day("2026-11-20"), day("2026-11-30")));
    load(&base, &mapping, FIRST, "2026-11-30", 10).await;
    let loaded1 = Loaded {
        cut: day("2026-11-30"),
        load: Some(FIRST.into()),
        first,
        until,
    };

    // Then a late row inside the overlap (11-28), one before it (11-21, a
    // correction the overlap does not reach) and a new day each up to
    // 12-06.
    let new: Vec<String> = (0..6)
        .map(|i| format!("({}, DATE '2026-12-01' + INTERVAL '{i}' DAY, 1e0)", 20 + i))
        .collect();
    rows(
        &base,
        ADMIN,
        &format!(
            "INSERT INTO memory.ops.tx VALUES (11, DATE '2026-11-28', NULL), \
             (12, DATE '2026-11-21', 5e0), {}",
            new.join(", ")
        ),
    )
    .await;

    // The second cut reads from the first's end less two days.
    let (first2, until2) = next_range(day("2026-12-07"), &inc, std::slice::from_ref(&loaded1));
    assert_eq!((first2, until2), (day("2026-11-28"), day("2026-12-07")));
    let days = u32::try_from((until2 - first2).num_days()).unwrap();
    load(&base, &mapping, SECOND, "2026-12-07", days).await;
    let second = |sql: &str| sql.replace("{L}", SECOND);
    let read2 = rows(
        &base,
        ADMIN,
        &second("SELECT count(*) FROM lake.tx_bronze.tx WHERE _load = '{L}'"),
    )
    .await;
    assert_eq!(read2, [[json!(9)]], "11-28 twice, 11-29 and six new days");

    // Its window (11-27 to 12-06) across both loads: each row once.
    let loaded2 = Loaded {
        cut: day("2026-12-07"),
        load: Some(SECOND.into()),
        first: first2,
        until: until2,
    };
    let across = pieces(day("2026-12-07"), 10, &[loaded1.clone(), loaded2.clone()]);
    let tp = trino_pieces(&across);
    let cut = Cut::parse("2026-12-07").unwrap();
    let snapshot = rows(
        &base,
        ADMIN,
        &trino::current_snapshot(&lake("tx_silver")).unwrap(),
    )
    .await[0][0]
        .as_i64()
        .unwrap();
    let window = Window {
        field: "Day",
        column: "fecha",
        pieces: &tp,
        key_fields: &[],
        key_columns: &[],
        deletions: false,
        files: None,
    };
    let relation = trino::accepted(
        &Pinned {
            table: lake("tx_silver"),
            snapshot,
        },
        &Accepted {
            cut: &cut,
            load: Some(SECOND),
            across: Some(window.silver()),
        },
    )
    .unwrap();
    let counted = rows(
        &base,
        ADMIN,
        &format!("SELECT count(*), count(DISTINCT \"Id\") FROM {relation} s"),
    )
    .await;
    assert_eq!(
        counted,
        [[json!(10), json!(10)]],
        "11-27 to 12-06, no row twice"
    );

    // The evaluation reads the same window: 10 records, one amount missing.
    let (rules, problems) = compile(&quality_rules::parse(RULES).unwrap(), &mapping.schema());
    assert!(problems.is_empty(), "{problems:?}");
    let types: BTreeMap<String, String> = listed.into_iter().collect();
    let input = EvaluateInput {
        mapping: &mapping,
        rules: &rules,
        measures: &[],
        tables: &Tables::new(),
        references: &[],
        silver: Some(lake("tx_silver")),
        bronze: lake("tx_bronze"),
        load: Some(SECOND),
        across: Some(window),
        previous: None,
        bronze_types: &types,
        rules_commit: "c0ffee",
        exact_sort_limit: 1_000_000,
        at: Default::default(),
        campaigns: &[],
    };
    let e = "0b9c6a1e-0000-4000-8000-0000000001e1";
    let b = evaluate(&job(e, "evaluate", Some("2026-12-07"), Some(1)), &input).unwrap();
    run_bundle(&base, &b, "job_rules_tx", "job_report_tx")
        .await
        .unwrap();
    let results = rows(
        &base,
        ADMIN,
        "SELECT rule, applies, failures FROM gold.quality_gold.v_rule_results \
         WHERE dataset = 'tx' ORDER BY rule",
    )
    .await;
    assert_eq!(results, [[json!("A1"), json!(10), json!(1)]]);

    // An audit corrects 11-29 (its amount removed) and deletes the late
    // row of 11-28 at the source: the fingerprint finds both days changed
    // and the third cut (12-08) reads them again besides its own days.
    // (The memory connector modifies no row: the table is made again.)
    for sql in [
        "CREATE TABLE memory.ops.tx_next AS SELECT id, fecha, \
         CASE WHEN id = 10 THEN CAST(NULL AS double) ELSE valor END AS valor \
         FROM memory.ops.tx WHERE id <> 11",
        "DROP TABLE memory.ops.tx",
        "ALTER TABLE memory.ops.tx_next RENAME TO memory.ops.tx",
    ] {
        rows(&base, ADMIN, sql).await;
    }
    let (first3, until3) = next_range(day("2026-12-08"), &inc, &[loaded1.clone(), loaded2.clone()]);
    assert_eq!((first3, until3), (day("2026-12-05"), day("2026-12-08")));
    let c = |s: &str| Cut::parse(s).unwrap();
    let corrected = [
        (c("2026-11-28"), c("2026-11-29")),
        (c("2026-11-29"), c("2026-11-30")),
    ];
    load_also(&base, &mapping, THIRD, "2026-12-08", 3, &corrected).await;
    let read3 = rows(
        &base,
        ADMIN,
        &format!("SELECT count(*) FROM lake.tx_bronze.tx WHERE _load = '{THIRD}'"),
    )
    .await;
    assert_eq!(read3, [[json!(4)]], "11-28, 11-29, 12-05 and 12-06");
    let range = |first: &str, until: &str| Loaded {
        cut: day("2026-12-08"),
        load: Some(THIRD.into()),
        first: day(first),
        until: day(until),
    };
    let loaded = [
        loaded1,
        loaded2,
        range("2026-12-05", "2026-12-08"),
        range("2026-11-28", "2026-11-29"),
        range("2026-11-29", "2026-11-30"),
    ];
    let tp = trino_pieces(&pieces(day("2026-12-08"), 10, &loaded));
    let cut8 = Cut::parse("2026-12-08").unwrap();
    let snapshot = rows(
        &base,
        ADMIN,
        &trino::current_snapshot(&lake("tx_silver")).unwrap(),
    )
    .await[0][0]
        .as_i64()
        .unwrap();
    let relation = trino::accepted(
        &Pinned {
            table: lake("tx_silver"),
            snapshot,
        },
        &Accepted {
            cut: &cut8,
            load: Some(THIRD),
            across: Some(
                Window {
                    field: "Day",
                    column: "fecha",
                    pieces: &tp,
                    key_fields: &[],
                    key_columns: &[],
                    deletions: false,
                    files: None,
                }
                .silver(),
            ),
        },
    )
    .unwrap();
    let seen = rows(
        &base,
        ADMIN,
        &format!(
            "SELECT count(*), count(DISTINCT \"Id\"), count_if(\"Amount\" IS NULL), \
             count_if(\"Id\" = '11') FROM {relation} s"
        ),
    )
    .await;
    assert_eq!(
        seen,
        [[json!(8), json!(8), json!(1), json!(0)]],
        "11-28 to 12-07: the deleted row gone, the corrected amount read"
    );
}

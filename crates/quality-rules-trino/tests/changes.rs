//! A `cdc` load on Trino 484 (decision 0109): the changes a source's own
//! log kept between two versions, read through its catalog's
//! `system.query` into bronze on Iceberg, and a cut read by key across
//! the whole load and the changes. Runs when `QD_TRINO_URL` names a Trino
//! with an Iceberg `lake` and `QD_CDC_SOURCES` lists the sources set up
//! for it (`sqlserver`, `postgres`): `src_sqlserver` with
//! `dbo.QdCdcTest (Id int PRIMARY KEY, Valor decimal(18,2), Fecha date)`
//! under Change Tracking, rows 1 to 3; `src_pg` with
//! `public.tx (id bigint PRIMARY KEY, valor numeric(18,2), fecha date)`,
//! rows 1 to 3, and a `test_decoding` slot `qd_tx`. The test's user
//! writes the sources' tables.

mod trino;

use quality_rules_trino::{
    accepted, advance_slot, create_bronze, extract, extract_changes, source_version, Accepted,
    Across, ChangeLog, Changes, Cut, Piece, Pinned, Source, SourceColumn, TablePath,
};
use serde_json::{json, Value};

fn sources() -> Vec<String> {
    std::env::var("QD_CDC_SOURCES")
        .unwrap_or_default()
        .split(',')
        .map(str::to_owned)
        .filter(|s| !s.is_empty())
        .collect()
}

async fn version(base: &str, table: &TablePath, log: ChangeLog<'_>) -> (i64, i64) {
    let r = trino::rows(base, &source_version(table, log).unwrap().sql).await;
    let n = |v: &Value| v.as_i64().unwrap();
    (n(&r[0][0]), n(&r[0][1]))
}

async fn snapshot(base: &str, t: &TablePath) -> i64 {
    let sql = quality_rules_trino::current_snapshot(t).unwrap();
    trino::rows(base, &sql).await[0][0].as_i64().unwrap()
}

#[tokio::test]
#[allow(clippy::too_many_lines)] // one scenario per source
async fn on_trino_a_cdc_load_reads_the_changes_and_a_cut_each_keys_newest_row() {
    let Some(base) = trino::url() else { return };
    for engine in sources() {
        let (table, log, spelled, int) = match engine.as_str() {
            "sqlserver" => (
                TablePath {
                    catalog: "src_sqlserver".into(),
                    namespace: "dbo".into(),
                    table: "QdCdcTest".into(),
                },
                ChangeLog::ChangeTracking,
                ["Id", "Valor", "Fecha"],
                "integer",
            ),
            "postgres" => (
                TablePath {
                    catalog: "src_pg".into(),
                    namespace: "public".into(),
                    table: "tx".into(),
                },
                ChangeLog::LogicalDecoding { slot: "qd_tx" },
                ["id", "valor", "fecha"],
                "bigint",
            ),
            other => panic!("unknown source {other}"),
        };
        let ns = format!("cdc_{engine}");
        let bronze = TablePath {
            catalog: "lake".into(),
            namespace: ns.clone(),
            table: "bronze".into(),
        };
        let listed: Vec<(String, String)> =
            [("id", int), ("valor", "decimal(18,2)"), ("fecha", "date")]
                .iter()
                .map(|(n, t)| ((*n).to_owned(), (*t).to_owned()))
                .collect();
        trino::rows(&base, &format!("CREATE SCHEMA IF NOT EXISTS lake.{ns}")).await;
        trino::rows(&base, &format!("DROP TABLE IF EXISTS lake.{ns}.bronze")).await;
        let create = create_bronze(&bronze, &listed).unwrap().sql;
        trino::rows(&base, &create).await;
        trino::rows(
            &base,
            &format!("ALTER TABLE lake.{ns}.bronze ADD COLUMN _deleted boolean"),
        )
        .await;
        // The whole load, at the version read before it.
        let (v1, _) = version(&base, &table, log).await;
        let c1 = Cut::parse("2026-12-07").unwrap();
        let whole = extract(
            &bronze,
            &Source::whole(&table),
            &listed,
            (&c1, "whole"),
            None,
        )
        .unwrap()
        .sql;
        trino::rows(&base, &whole).await;
        // The source changes: 2 corrected, 3 deleted, 4 added.
        let t = format!("{}.{}.{}", table.catalog, table.namespace, table.table);
        let c = |i: usize| spelled[i].to_ascii_lowercase();
        for sql in [
            format!("UPDATE {t} SET {} = 25 WHERE {} = 2", c(1), c(0)),
            format!("DELETE FROM {t} WHERE {} = 3", c(0)),
            format!("INSERT INTO {t} VALUES (4, 40, DATE '2026-12-04')"),
        ] {
            trino::rows(&base, &sql).await;
        }
        let (v2, min_valid) = version(&base, &table, log).await;
        assert!(
            v2 > v1 && min_valid <= v1,
            "{engine}: {v1} {v2} {min_valid}"
        );
        let columns: Vec<SourceColumn> = listed
            .iter()
            .zip(spelled)
            .map(|((l, ty), s)| SourceColumn {
                source: s.to_owned(),
                listed: l.clone(),
                ty: ty.clone(),
            })
            .collect();
        let changes = Changes {
            table: &table,
            log,
            key: &[spelled[0]],
            columns: &columns,
            from: v1,
            to: v2,
        };
        let c2 = Cut::parse("2026-12-14").unwrap();
        let load = extract_changes(&bronze, &changes, (&c2, "changes"))
            .unwrap()
            .sql;
        trino::rows(&base, &load).await;
        let read = trino::rows(
            &base,
            &format!(
                "SELECT id, CAST(valor AS double), _deleted FROM lake.{ns}.bronze \
                 WHERE _load = 'changes' ORDER BY id"
            ),
        )
        .await;
        assert_eq!(
            read,
            [
                vec![json!(2), json!(25.0), json!(false)],
                vec![json!(3), Value::Null, json!(true)],
                vec![json!(4), json!(40.0), json!(false)],
            ],
            "{engine}"
        );
        // A cut read by key across both loads.
        let pieces = [("2026-12-07", "whole"), ("2026-12-14", "changes")].map(|(cut, l)| Piece {
            cut: Cut::parse(cut).unwrap(),
            load: Some(l.into()),
            first: Cut::parse("2025-12-14").unwrap(),
            until: c2.clone(),
        });
        let key = ["id".to_string()];
        let pinned = Pinned {
            table: bronze.clone(),
            snapshot: snapshot(&base, &bronze).await,
        };
        let a = Accepted {
            cut: &c2,
            load: Some("changes"),
            across: Some(Across {
                column: "",
                pieces: &pieces,
                key: &key,
                deletions: true,
                files: None,
            }),
        };
        let rel = accepted(&pinned, &a).unwrap();
        let cut = trino::rows(
            &base,
            &format!("SELECT id, CAST(valor AS double) FROM {rel} x ORDER BY id"),
        )
        .await;
        assert_eq!(
            cut,
            [
                vec![json!(1), json!(10.0)],
                vec![json!(2), json!(25.0)],
                vec![json!(4), json!(40.0)],
            ],
            "{engine}"
        );
        // The slot advanced to the read's end frees what came before.
        if let ChangeLog::LogicalDecoding { slot } = log {
            trino::rows(&base, &advance_slot(&table.catalog, slot, v2).unwrap().sql).await;
            let (_, min_valid) = version(&base, &table, log).await;
            assert_eq!(min_valid, v2, "{engine}");
        }
        // Put the source back for the next run.
        for sql in [
            format!("UPDATE {t} SET {} = 20 WHERE {} = 2", c(1), c(0)),
            format!("DELETE FROM {t} WHERE {} = 4", c(0)),
            format!("INSERT INTO {t} VALUES (3, 30, DATE '2026-12-03')"),
        ] {
            trino::rows(&base, &sql).await;
        }
    }
}

/// The fingerprint per day on PostgreSQL (decision 0109): one row per day
/// with rows, as Trino types them; a changed value moves the day's hash.
#[tokio::test]
async fn on_trino_a_postgres_fingerprint_is_one_row_per_day() {
    let Some(base) = trino::url() else { return };
    if !sources().iter().any(|s| s == "postgres") {
        return;
    }
    let table = TablePath {
        catalog: "src_pg".into(),
        namespace: "public".into(),
        table: "tx".into(),
    };
    let (first, until) = (
        Cut::parse("2026-11-01").unwrap(),
        Cut::parse("2026-12-07").unwrap(),
    );
    let sql = quality_rules_trino::pg_fingerprints(
        &table,
        "fecha",
        &["id", "valor", "fecha"],
        (&first, &until),
    )
    .unwrap()
    .sql;
    let before = trino::rows(&base, &format!("SELECT * FROM ({sql}) ORDER BY day")).await;
    assert_eq!(before.len(), 3, "{before:?}");
    assert!(before.iter().all(|r| r[1] == json!(1)), "{before:?}");
    trino::rows(&base, "UPDATE src_pg.public.tx SET valor = 21 WHERE id = 2").await;
    let after = trino::rows(&base, &format!("SELECT * FROM ({sql}) ORDER BY day")).await;
    trino::rows(&base, "UPDATE src_pg.public.tx SET valor = 20 WHERE id = 2").await;
    let changed: Vec<&Value> = before
        .iter()
        .zip(&after)
        .filter(|(b, a)| b != a)
        .map(|(b, _)| &b[0])
        .collect();
    assert_eq!(changed, [&json!("2026-12-02")]);
}

/// An `upsert` by SQL Server's `rowversion` (decision 0109): Trino lists it
/// as `varbinary`; the rows changed between two bounds are read, and a
/// cut read by key holds the corrected row once.
#[tokio::test]
#[allow(clippy::too_many_lines)] // one scenario
async fn on_trino_an_upsert_by_rowversion_reads_the_rows_changed_between_two_bounds() {
    use quality_rules_trino::{extract_counted, Counted, Counter};
    let Some(base) = trino::url() else { return };
    if !sources().iter().any(|s| s == "sqlserver") {
        return;
    }
    let table = TablePath {
        catalog: "src_sqlserver".into(),
        namespace: "dbo".into(),
        table: "QdCdcTest".into(),
    };
    let ty = trino::rows(
        &base,
        "SELECT data_type FROM src_sqlserver.information_schema.columns \
         WHERE table_schema = 'dbo' AND table_name = 'qdcdctest' AND column_name = 'rv'",
    )
    .await;
    assert_eq!(ty, [[json!("varbinary")]]);
    let counter = Counter::RowVersion { source: "RV" };
    let bronze = TablePath {
        catalog: "lake".into(),
        namespace: "upsert_rv".into(),
        table: "bronze".into(),
    };
    let listed: Vec<(String, String)> = [("id", "integer"), ("valor", "decimal(18,2)")]
        .iter()
        .map(|(n, t)| ((*n).to_owned(), (*t).to_owned()))
        .collect();
    trino::rows(&base, "CREATE SCHEMA IF NOT EXISTS lake.upsert_rv").await;
    trino::rows(&base, "DROP TABLE IF EXISTS lake.upsert_rv.bronze").await;
    trino::rows(&base, &create_bronze(&bronze, &listed).unwrap().sql).await;
    let v1 = bound(&base, counter).await;
    let c1 = Cut::parse("2026-12-07").unwrap();
    let whole = extract(
        &bronze,
        &Source::whole(&table),
        &listed,
        (&c1, "whole"),
        None,
    )
    .unwrap()
    .sql;
    trino::rows(&base, &whole).await;
    trino::rows(
        &base,
        "UPDATE src_sqlserver.dbo.qdcdctest SET valor = 27 WHERE id = 2",
    )
    .await;
    let v2 = bound(&base, counter).await;
    assert!(v2 > v1, "{v1} {v2}");
    let columns: Vec<SourceColumn> = listed
        .iter()
        .zip(["Id", "Valor"])
        .map(|((l, ty), s)| SourceColumn {
            source: s.into(),
            listed: l.clone(),
            ty: ty.clone(),
        })
        .collect();
    let c2 = Cut::parse("2026-12-14").unwrap();
    let counted = Counted {
        table: &table,
        counter,
        columns: &columns,
        from: v1,
        to: v2,
    };
    let load = extract_counted(&bronze, &counted, (&c2, "delta"))
        .unwrap()
        .sql;
    trino::rows(&base, &load).await;
    let delta = trino::rows(
        &base,
        "SELECT id, CAST(valor AS double) FROM lake.upsert_rv.bronze WHERE _load = 'delta'",
    )
    .await;
    assert_eq!(delta, [vec![json!(2), json!(27.0)]]);
    let pieces = [("2026-12-07", "whole"), ("2026-12-14", "delta")].map(|(cut, l)| Piece {
        cut: Cut::parse(cut).unwrap(),
        load: Some(l.into()),
        first: Cut::parse("2025-12-14").unwrap(),
        until: c2.clone(),
    });
    let key = ["id".to_string()];
    let pinned = Pinned {
        table: bronze.clone(),
        snapshot: snapshot(&base, &bronze).await,
    };
    let a = Accepted {
        cut: &c2,
        load: Some("delta"),
        across: Some(Across {
            column: "",
            pieces: &pieces,
            key: &key,
            deletions: false,
            files: None,
        }),
    };
    let rel = accepted(&pinned, &a).unwrap();
    let cut = trino::rows(
        &base,
        &format!("SELECT id, CAST(valor AS double) FROM {rel} x ORDER BY id"),
    )
    .await;
    trino::rows(
        &base,
        "UPDATE src_sqlserver.dbo.qdcdctest SET valor = 20 WHERE id = 2",
    )
    .await;
    assert_eq!(
        cut,
        [
            vec![json!(1), json!(10.0)],
            vec![json!(2), json!(27.0)],
            vec![json!(3), json!(30.0)],
        ]
    );
}

async fn bound(base: &str, counter: quality_rules_trino::Counter<'_>) -> i64 {
    let sql = quality_rules_trino::counter_version(&table_of(), counter)
        .unwrap()
        .sql;
    trino::rows(base, &sql).await[0][0].as_i64().unwrap()
}

fn table_of() -> TablePath {
    TablePath {
        catalog: "src_sqlserver".into(),
        namespace: "dbo".into(),
        table: "QdCdcTest".into(),
    }
}

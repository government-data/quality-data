//! Bronze and silver loads on Trino (decision 0090, point 5, step 13).

use quality::layers::SourceClass;
use quality::mapping::Mapping;
use quality_rules_trino::{
    accepted, create_schema, create_silver, delete_load, derive_silver, derive_silver_with,
    loads_of_cut, migrate_to_loads, prepare, Accepted, Across, Cut, FilePiece, Piece, Pinned,
    TablePath,
};

fn cut() -> Cut {
    Cut::parse("2026-10-31").unwrap()
}

fn path(ns: &str) -> TablePath {
    TablePath {
        catalog: "lake".into(),
        namespace: ns.into(),
        table: "clients_2026".into(),
    }
}

const MAPPING: &str = "dataset: clients
source: clients_2026
fields:
  Documento: { column: doc, type: text, semantic: document, roles: [entity] }
  Saldo: { column: balance, type: number }
";

#[test]
fn a_reader_takes_the_accepted_load_pinned() {
    let c0 = cut();
    let p = Pinned {
        table: path("clients_bronze"),
        snapshot: 9,
    };
    let at = "\"lake\".\"clients_bronze\".\"clients_2026\" FOR VERSION AS OF 9";
    let load = Accepted::load(&c0, Some("job-1"));
    assert_eq!(
        accepted(&p, &load).unwrap(),
        format!("(SELECT * FROM {at} WHERE cut = DATE '2026-10-31' AND _load = 'job-1')")
    );
    let legacy = Accepted::load(&c0, None);
    assert!(accepted(&p, &legacy)
        .unwrap()
        .ends_with("AND _load IS NULL)"));
}

/// Decision 0109: an incremental cut reads its window across loads, each
/// piece's days from its load by the table's column; no piece reads none.
#[test]
fn an_incremental_cut_reads_its_window_across_its_loads() {
    let p = Pinned {
        table: path("tx_silver"),
        snapshot: 9,
    };
    let c = |s: &str| quality_rules_trino::Cut::parse(s).unwrap();
    let pieces = [
        Piece {
            cut: c("2026-11-30"),
            load: Some("job-a".into()),
            first: c("2026-11-20"),
            until: c("2026-11-27"),
        },
        Piece {
            cut: c("2026-12-07"),
            load: Some("job-b".into()),
            first: c("2026-11-27"),
            until: c("2026-12-07"),
        },
    ];
    let cut7 = c("2026-12-07");
    let a = Accepted {
        cut: &cut7,
        load: Some("job-b"),
        across: Some(Across {
            column: "FechaProceso",
            pieces: &pieces,
            key: &[],
            deletions: false,
            files: None,
        }),
    };
    assert_eq!(
        accepted(&p, &a).unwrap(),
        "(SELECT * FROM \"lake\".\"tx_silver\".\"clients_2026\" FOR VERSION AS OF 9 WHERE \
         (cut = DATE '2026-11-30' AND _load = 'job-a' AND \"FechaProceso\" >= DATE '2026-11-20' AND \"FechaProceso\" < DATE '2026-11-27') OR \
         (cut = DATE '2026-12-07' AND _load = 'job-b' AND \"FechaProceso\" >= DATE '2026-11-27' AND \"FechaProceso\" < DATE '2026-12-07'))"
    );
    let none = Accepted {
        across: Some(Across {
            column: "FechaProceso",
            pieces: &[],
            key: &[],
            deletions: false,
            files: None,
        }),
        ..a
    };
    assert!(accepted(&p, &none).unwrap().ends_with("WHERE FALSE)"));
}

/// Decision 0109: a keyed cut reads each key's row from the newest of its
/// loads, a deletion none, then its window's days.
#[test]
fn a_keyed_cut_reads_each_keys_newest_row_across_its_loads() {
    let p = Pinned {
        table: path("tx_silver"),
        snapshot: 9,
    };
    let c = |s: &str| quality_rules_trino::Cut::parse(s).unwrap();
    let piece = |cut: &str, load: &str| Piece {
        cut: c(cut),
        load: Some(load.into()),
        first: c("2025-12-07"),
        until: c("2026-12-07"),
    };
    let pieces = [piece("2026-11-30", "job-a"), piece("2026-12-07", "job-b")];
    let cut7 = c("2026-12-07");
    let key = ["Id".to_string()];
    let a = Accepted {
        cut: &cut7,
        load: Some("job-b"),
        across: Some(Across {
            column: "Fecha",
            pieces: &pieces,
            key: &key,
            deletions: true,
            files: None,
        }),
    };
    let at = "\"lake\".\"tx_silver\".\"clients_2026\" FOR VERSION AS OF 9";
    let loads = |x: &str| {
        format!(
            "(({x}.cut = DATE '2026-11-30' AND {x}._load = 'job-a') OR \
             ({x}.cut = DATE '2026-12-07' AND {x}._load = 'job-b'))"
        )
    };
    assert_eq!(
        accepted(&p, &a).unwrap(),
        format!(
            "(SELECT o.* FROM {at} o WHERE {} AND NOT EXISTS (SELECT 1 FROM {at} n WHERE {} \
             AND n.cut > o.cut AND n.\"Id\" = o.\"Id\") AND o._deleted IS NOT TRUE AND \
             o.\"Fecha\" >= DATE '2025-12-07' AND o.\"Fecha\" < DATE '2026-12-07')",
            loads("o"),
            loads("n")
        )
    );
    let no_window = Accepted {
        across: Some(Across {
            column: "",
            pieces: &pieces,
            key: &key,
            deletions: false,
            files: None,
        }),
        ..a
    };
    let s = accepted(&p, &no_window).unwrap();
    assert!(s.ends_with("n.\"Id\" = o.\"Id\"))"), "{s}");
}

#[test]
fn silver_is_derived_by_one_insert_with_its_digest_and_load() {
    let c0 = cut();
    let m = Mapping::parse(MAPPING).unwrap();
    let create = create_silver(&path("clients_silver"), &m).unwrap().sql;
    assert!(create.ends_with(
        "\"_mapping\" VARCHAR, cut DATE, _load VARCHAR) WITH (partitioning = ARRAY['cut', '_load'])"
    ));
    let p = Pinned {
        table: path("clients_bronze"),
        snapshot: 9,
    };
    let a = Accepted::load(&c0, Some("job-1"));
    let s = derive_silver(
        &path("clients_silver"),
        &m,
        (&p, &a),
        "job-2",
        "d1g3st",
        |_| SourceClass::Other,
    )
    .unwrap()
    .sql;
    assert!(s.starts_with(
        "INSERT INTO \"lake\".\"clients_silver\".\"clients_2026\" (\"Documento\", \"Saldo\", \
         \"_entity_key\", \"_entity_key_normalized\", \"_mapping\", cut, _load) SELECT "
    ));
    assert!(s.contains("trim(LEADING '0' FROM regexp_replace("));
    assert!(s.contains("'d1g3st', DATE '2026-10-31', 'job-2' FROM (SELECT "));
    assert!(!s.contains("DELETE") && !s.contains("MERGE"));
}

#[test]
fn an_old_table_moves_to_loads_and_a_superseded_load_goes_by_partition() {
    let steps: Vec<String> = migrate_to_loads(&path("clients_bronze"))
        .unwrap()
        .into_iter()
        .map(|s| s.sql)
        .collect();
    assert!(steps[0].ends_with("ADD COLUMN IF NOT EXISTS _load VARCHAR"));
    assert!(steps[1].ends_with("SET PROPERTIES partitioning = ARRAY['cut', '_load']"));
    assert!(steps[2].ends_with("EXECUTE optimize"));
    assert_eq!(
        loads_of_cut(&path("clients_bronze"), &cut()).unwrap().sql,
        "SELECT partition._load FROM \"lake\".\"clients_bronze\".\"clients_2026$partitions\" \
         WHERE partition.cut = DATE '2026-10-31'"
    );
    assert!(delete_load(&path("clients_bronze"), &cut(), "job-1")
        .unwrap()
        .sql
        .ends_with("WHERE cut = DATE '2026-10-31' AND _load = 'job-1'"));
}

/// Rulings 66 and 68: a `prepare` job creates bronze (typed as Trino lists
/// the source) and silver if missing, then adds any mapped column they
/// lack, so a changed mapping prepares again.
#[test]
fn prepare_creates_both_tables_then_adds_missing_columns() {
    let m = Mapping::parse(MAPPING).unwrap();
    let listed = [
        ("doc".to_string(), "varchar(20)".to_string()),
        ("balance".to_string(), "decimal(12,2)".to_string()),
        ("other".to_string(), "tinyint".to_string()),
    ];
    assert!(
        prepare(&path("b"), Some(&path("s")), &m, &listed[..1]).is_err(),
        "balance not listed"
    );
    let steps: Vec<String> = prepare(
        &path("clients_bronze"),
        Some(&path("clients_silver")),
        &m,
        &listed,
    )
    .unwrap()
    .into_iter()
    .map(|s| s.sql)
    .collect();
    assert_eq!(
        steps[0],
        "CREATE TABLE IF NOT EXISTS \"lake\".\"clients_bronze\".\"clients_2026\" \
         (\"doc\" varchar(20), \"balance\" decimal(12,2), cut DATE, _load VARCHAR) \
         WITH (partitioning = ARRAY['cut', '_load'])"
    );
    assert_eq!(
        steps[1],
        "ALTER TABLE \"lake\".\"clients_bronze\".\"clients_2026\" ADD COLUMN IF NOT EXISTS \"doc\" varchar(20)"
    );
    assert!(steps[3].starts_with("CREATE TABLE IF NOT EXISTS \"lake\".\"clients_silver\""));
    assert!(steps[3].contains("\"Documento\" VARCHAR, \"Saldo\" DOUBLE"));
    assert!(steps
        .iter()
        .skip(4)
        .all(|s| s.contains("ADD COLUMN IF NOT EXISTS")));
    assert!(steps.iter().all(|s| !s.contains("DROP")));
}

/// Trino lowercases names: a mapping written with the source's own case
/// (`column: DOC`) finds `doc` in the listing, and bronze takes `doc`.
#[test]
fn prepare_matches_a_mixed_case_column_with_trinos_listing() {
    let m = Mapping::parse(&MAPPING.replace("column: doc", "column: DOC")).unwrap();
    let listed = [
        ("doc".to_string(), "varchar(20)".to_string()),
        ("balance".to_string(), "decimal(12,2)".to_string()),
    ];
    let steps = prepare(&path("b"), Some(&path("s")), &m, &listed).unwrap();
    assert!(steps[0]
        .sql
        .contains("(\"doc\" varchar(20), \"balance\" decimal(12,2),"));
}

/// A `prepare` makes its dataset's own schemas first (ruling of 2026-12-01
/// on finding (1)); each can run twice.
#[test]
fn a_layer_schema_is_created_if_missing() {
    assert_eq!(
        create_schema("lake_maint", "clients_bronze").unwrap().sql,
        "CREATE SCHEMA IF NOT EXISTS \"lake_maint\".\"clients_bronze\""
    );
}

/// Decision 0114, amended 2026-12-21: a files cut reads every loaded
/// file's rows from its load, by `_file`, no day kept; with a key, each
/// key's rows from the file landed last.
#[test]
fn a_files_cut_reads_its_loaded_files_by_file() {
    let p = Pinned {
        table: path("movs_silver"),
        snapshot: 9,
    };
    let c = |s: &str| Cut::parse(s).unwrap();
    let file = |cut: &str, load: &str, f: &str, order| FilePiece {
        cut: c(cut),
        load: load.into(),
        file: f.into(),
        order,
    };
    let files = [
        file("2026-12-20", "l1", "aa/a.csv", 1),
        file("2026-12-20", "l1", "bb/b.csv", 2),
        file("2026-12-21", "l2", "cc/a.csv", 4),
    ];
    let cut = c("2026-12-21");
    let across = |key: &'static [String], files: &'static [FilePiece]| Accepted {
        cut: Box::leak(Box::new(cut.clone())),
        load: Some("l2"),
        across: Some(Across {
            column: "Fecha",
            pieces: &[],
            key,
            deletions: false,
            files: Some(files),
        }),
    };
    let files: &'static [FilePiece] = Box::leak(Box::new(files));
    let at = "\"lake\".\"movs_silver\".\"clients_2026\" FOR VERSION AS OF 9";
    let pieces = |x: &str| {
        format!(
            "(({x}cut = DATE '2026-12-20' AND {x}_load = 'l1' AND {x}_file IN ('aa/a.csv', 'bb/b.csv')) OR \
             ({x}cut = DATE '2026-12-21' AND {x}_load = 'l2' AND {x}_file IN ('cc/a.csv')))"
        )
    };
    assert_eq!(
        accepted(&p, &across(&[], files)).unwrap(),
        format!("(SELECT * FROM {at} WHERE {})", pieces(""))
    );
    let key: &'static [String] = Box::leak(Box::new(["Id".to_string()]));
    let order = |x: &str| {
        format!("(CASE {x}._file WHEN 'aa/a.csv' THEN 1 WHEN 'bb/b.csv' THEN 2 WHEN 'cc/a.csv' THEN 4 END)")
    };
    assert_eq!(
        accepted(&p, &across(key, files)).unwrap(),
        format!(
            "(SELECT o.* FROM {at} o WHERE {} AND NOT EXISTS (SELECT 1 FROM {at} n \
             WHERE {} AND n.\"Id\" = o.\"Id\" AND {} > {}))",
            pieces("o."),
            pieces("n."),
            order("n"),
            order("o")
        )
    );
    assert!(accepted(&p, &across(key, &[]))
        .unwrap()
        .ends_with("WHERE FALSE)"));
}

/// A files dataset's silver keeps each row's provenance.
#[test]
fn a_files_silver_keeps_its_provenance() {
    let m = Mapping::parse(MAPPING).unwrap();
    let c0 = cut();
    let s = derive_silver_with(
        &path("clients_silver"),
        &m,
        ("\"b\"", &c0),
        ("job-1", "d"),
        |_| SourceClass::Other,
        true,
    )
    .unwrap()
    .sql;
    assert!(
        s.contains("\"_file\", \"_sheet\", \"_line\", \"_offset\", cut, _load) SELECT"),
        "{s}"
    );
    assert!(s.contains("\"_file\" AS \"_file\""), "{s}");
    let src = [
        ("doc".to_string(), "varchar".to_string()),
        ("balance".to_string(), "double".to_string()),
        ("_file".to_string(), "varchar".to_string()),
        ("_line".to_string(), "bigint".to_string()),
    ];
    let prep = prepare(&path("b"), Some(&path("s")), &m, &src).unwrap();
    assert!(prep.iter().any(|st| st
        .sql
        .contains("\"s\".\"clients_2026\" ADD COLUMN IF NOT EXISTS \"_file\"")));
}

#[test]
fn a_derived_field_is_a_silver_column_and_a_failure_is_named() {
    let m = Mapping::parse(
        "dataset: cuentas\nsource: cuentas\nfields:\n  \
         Saldo: { column: saldo, type: number }\n  \
         Tasa: { column: tasa, type: number }\n\
         derived:\n  Interes: { expr: 'Saldo * Tasa / 100', type: number }\n",
    )
    .unwrap();
    let create = create_silver(&path("cuentas_silver"), &m).unwrap().sql;
    assert!(
        create.contains("\"Interes\" DOUBLE, \"_not_derived\" VARCHAR"),
        "{create}"
    );
    let p = Pinned {
        table: path("cuentas_bronze"),
        snapshot: 1,
    };
    let c0 = cut();
    let a = Accepted::load(&c0, Some("job-1"));
    let s = derive_silver(&path("cuentas_silver"), &m, (&p, &a), "job-2", "d", |_| {
        SourceClass::Other
    })
    .unwrap()
    .sql;
    assert!(
        s.contains("(\"Saldo\", \"Tasa\", \"Interes\", \"_not_derived\", \"_mapping\""),
        "{s}"
    );
    assert!(
        s.contains("TRY(CAST((CAST((s.\"Saldo\" * s.\"Tasa\") AS DOUBLE)"),
        "{s}"
    );
    assert!(
        s.contains("CASE WHEN s.\"Saldo\" IS NOT NULL AND s.\"Tasa\" IS NOT NULL AND TRY("),
        "{s}"
    );
    assert!(s.contains("THEN 'Interes' END), '')"), "{s}");
    assert!(Mapping::parse(
        "dataset: c\nsource: c\nfields:\n  Saldo: { column: saldo, type: number }\n\
         derived:\n  X: { expr: 'Otro + 1', type: number }\n"
    )
    .is_err());
}

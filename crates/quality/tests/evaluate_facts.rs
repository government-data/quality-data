//! What an evaluate's compile gathers (decision 0090, amendment A1 point
//! 3) on an ephemeral PostgreSQL, as the app's role, with a stand-in
//! catalog: the mapping and rules at its commit, the cut's load and the
//! previous cut; a dataset with no mapping, rules that do not compile and
//! rules that reference another dataset refuse the job. Synthetic names.

use async_trait::async_trait;
use chrono::NaiveDate;
use contracts::ModuleRegistry;
use quality::catalog::{Catalog, CatalogSnapshot, DatasetMapping, RulesSource};
use quality::job_inputs::{evaluate_facts, FactsError, ReferenceFacts};
use quality::module::QualityModule;
use quality_store::module_migrations::PgModuleMigrator;
use sqlx::postgres::PgPoolOptions;

const MAPPING: &str = "dataset: loans\nsource: loans\nfields:\n  \
                       Code: { column: code, type: text }\n";
const RULES: &str = "dataset: loans\nrules:\n  \
                     - { id: R1, field: Code, check: required, severity: major, alert: a }\n";
const MISSING: &str = "dataset: loans\nreferences:\n  \
                       o: { dataset: nowhere, key: Code }\nrules: []\n";
const REFERENCES: &str = "dataset: loans\nreferences:\n  \
                          o: { dataset: groups, key: Code }\nrules: []\n";

/// `loans` with `rules`; `broken` with rules on a field it lacks.
struct Files(&'static str);

#[async_trait]
impl Catalog for Files {
    async fn snapshot(&self, dataset: &str) -> Result<Option<CatalogSnapshot>, String> {
        let rules = match dataset {
            "loans" => self.0,
            "broken" => {
                "dataset: broken\nrules:\n  \
                         - { id: R1, field: Nope, check: required, severity: major, alert: a }\n"
            }
            _ => return Ok(None),
        };
        Ok(Some(CatalogSnapshot {
            commit: "c0ffee".into(),
            mapping: MAPPING.replace("loans", dataset),
            rules: vec![RulesSource {
                file: "r.yaml".into(),
                yaml: rules.into(),
            }],
            others: if self.0 == REFERENCES {
                vec![DatasetMapping {
                    dataset: "groups".into(),
                    yaml: MAPPING.replace("loans", "groups"),
                }]
            } else {
                Vec::new()
            },
        }))
    }

    async fn mappings(&self) -> Result<Vec<DatasetMapping>, String> {
        Ok(Vec::new())
    }
}

fn day(d: &str) -> NaiveDate {
    d.parse().unwrap()
}

/// A database migrated, and the app's pool over the tables the facts read.
async fn app_db() -> (testkit::TestDb, sqlx::PgPool) {
    let db = testkit::spawn_test_db().await;
    sqlx::query("CREATE ROLE qd_queue LOGIN PASSWORD 'queue'")
        .execute(&db.pool)
        .await
        .unwrap();
    let mut migrator = PgModuleMigrator::load(&db.pool).await.unwrap();
    ModuleRegistry::new()
        .register(QualityModule::default())
        .run_migrations(&mut migrator)
        .unwrap();
    migrator.run(&db.pool).await.unwrap();
    let options = testkit::app_role(&db).await;
    for sql in [
        "GRANT USAGE ON SCHEMA quality TO app",
        "ALTER TABLE quality.cuts OWNER TO app",
        "ALTER TABLE quality.reference_refusals OWNER TO app",
        "ALTER TABLE quality.run_summary OWNER TO app",
        "ALTER TABLE quality.job_bundles OWNER TO app",
        "ALTER TABLE quality.job_reports OWNER TO app",
        "ALTER TABLE quality.load_ranges OWNER TO app",
        "ALTER TABLE quality.load_versions OWNER TO app",
        "ALTER TABLE quality.source_versions OWNER TO app",
        "ALTER TABLE quality.sources OWNER TO app",
        "ALTER TABLE quality.source_engines OWNER TO app",
    ] {
        sqlx::query(sql).execute(&db.pool).await.unwrap();
    }
    let app = PgPoolOptions::new()
        .max_connections(2)
        .connect_with(options)
        .await
        .unwrap();
    (db, app)
}

#[tokio::test]
async fn an_evaluate_reads_the_catalog_the_cuts_load_and_the_previous_cut() {
    let (_db, app) = app_db().await;
    sqlx::query(
        "INSERT INTO quality.cuts (dataset, cut, extract_job, due_at)
         VALUES ('loans', DATE '2026-10-31', '0b9c6a1e-0000-4000-8000-000000000003', now())",
    )
    .execute(&app)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO quality.run_summary (dataset, cut, job_id, records, duration_ms, rules_commit)
         VALUES ('loans', DATE '2026-08-31', gen_random_uuid(), 1, 1, 'a'),
                ('loans', DATE '2026-09-30', gen_random_uuid(), 1, 1, 'a'),
                ('loans', DATE '2026-10-31', gen_random_uuid(), 1, 1, 'a'),
                ('cards', DATE '2026-10-15', gen_random_uuid(), 1, 1, 'a')",
    )
    .execute(&app)
    .await
    .unwrap();

    let f = evaluate_facts(&app, &Files(RULES), "loans", day("2026-10-31"))
        .await
        .unwrap();
    assert_eq!(f.commit, "c0ffee");
    assert_eq!(f.mapping.dataset.value, "loans");
    assert_eq!(f.rules.len(), 1);
    assert_eq!(
        f.load.as_deref(),
        Some("0b9c6a1e-0000-4000-8000-000000000003")
    );
    assert_eq!(f.previous, Some(day("2026-09-30")));
    let first = evaluate_facts(&app, &Files(RULES), "loans", day("2026-08-31"))
        .await
        .unwrap();
    assert_eq!((first.load, first.previous), (None, None));

    let refs = evaluate_facts(&app, &Files(REFERENCES), "loans", day("2026-10-31")).await;
    assert_eq!(
        refs.unwrap_err(),
        FactsError::Refused("reference_cut_missing"),
        "groups has no such cut yet"
    );
    let kept: (String, String) = sqlx::query_as(
        "SELECT class, reference FROM quality.reference_refusals
          WHERE dataset = 'loans' AND cut = DATE '2026-10-31'",
    )
    .fetch_one(&app)
    .await
    .unwrap();
    assert_eq!(kept, ("reference_cut_missing".into(), "groups".into()));
    sqlx::query(
        "INSERT INTO quality.cuts (dataset, cut, extract_job, due_at)
         VALUES ('groups', DATE '2026-10-31', '0b9c6a1e-0000-4000-8000-000000000004', now())",
    )
    .execute(&app)
    .await
    .unwrap();
    let not_yet = evaluate_facts(&app, &Files(REFERENCES), "loans", day("2026-10-31")).await;
    assert_eq!(
        not_yet.unwrap_err(),
        FactsError::Refused("reference_cut_running"),
        "groups' cut has no silver yet: asked again, not read empty"
    );
    let state = |s: &'static str| {
        sqlx::query("UPDATE quality.cuts SET state = $1 WHERE dataset = 'groups'")
            .bind(s)
            .execute(&app)
    };
    state("failed").await.unwrap();
    let failed = evaluate_facts(&app, &Files(REFERENCES), "loans", day("2026-10-31")).await;
    assert_eq!(
        failed.unwrap_err(),
        FactsError::Refused("reference_cut_failed")
    );
    state("done").await.unwrap();
    let f = evaluate_facts(&app, &Files(REFERENCES), "loans", day("2026-10-31"))
        .await
        .unwrap();
    assert_eq!(f.tables["o"].path, ["lake", "groups_silver", "groups"]);
    assert_eq!(
        f.references,
        [ReferenceFacts {
            name: "o".into(),
            namespace: "groups_silver".into(),
            table: "groups".into(),
            load: Some("0b9c6a1e-0000-4000-8000-000000000004".into()),
            across: None,
        }]
    );
    for (catalog, dataset, class) in [
        (Files(RULES), "deposits", "no_mapping"),
        (Files(RULES), "broken", "rules_invalid"),
        (Files(MISSING), "loans", "reference_has_no_mapping"),
    ] {
        let refused = evaluate_facts(&app, &catalog, dataset, day("2026-10-31")).await;
        assert_eq!(
            refused.unwrap_err(),
            FactsError::Refused(class),
            "{dataset}"
        );
    }
}

#[tokio::test]
async fn the_cuts_load_is_its_last_extraction_run_reported_done() {
    let (_db, app) = app_db().await;
    sqlx::query(
        "INSERT INTO quality.cuts (dataset, cut, extract_job, due_at)
         VALUES ('loans', DATE '2026-10-31', '0b9c6a1e-0000-4000-8000-000000000003', now())",
    )
    .execute(&app)
    .await
    .unwrap();
    // Once a job runner reported the cut's extraction run done, its run is
    // the accepted load (ruling 67); a failed later one changes nothing.
    for (run, state, ago) in [("extract-run-1", "done", 2), ("extract-run-2", "failed", 1)] {
        sqlx::query(
            "INSERT INTO quality.job_bundles (run, kind, dataset, cut, digest, bundle, asked_by)
             VALUES ($1, 'extract', 'loans', DATE '2026-10-31', 'd', 'b', 'w')",
        )
        .bind(run)
        .execute(&app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO quality.job_reports (run, state, report, reported_by, received_at)
             VALUES ($1, $2, '{}', 'w', now() - make_interval(hours => $3))",
        )
        .bind(run)
        .bind(state)
        .bind(ago)
        .execute(&app)
        .await
        .unwrap();
    }
    let f = evaluate_facts(&app, &Files(RULES), "loans", day("2026-10-31"))
        .await
        .unwrap();
    assert_eq!(f.load.as_deref(), Some("extract-run-1"));
}

/// A database as the sources' listings need it, and the app's pool on it.
async fn listings_db() -> (testkit::TestDb, sqlx::PgPool) {
    let db = testkit::spawn_test_db().await;
    sqlx::query("CREATE ROLE qd_queue LOGIN PASSWORD 'queue'")
        .execute(&db.pool)
        .await
        .unwrap();
    let mut migrator = PgModuleMigrator::load(&db.pool).await.unwrap();
    ModuleRegistry::new()
        .register(QualityModule::default())
        .run_migrations(&mut migrator)
        .unwrap();
    migrator.run(&db.pool).await.unwrap();
    let options = testkit::app_role(&db).await;
    for sql in [
        "GRANT USAGE ON SCHEMA quality TO app",
        "ALTER TABLE quality.sources OWNER TO app",
        "ALTER TABLE quality.source_engines OWNER TO app",
        "ALTER TABLE quality.source_deletions OWNER TO app",
        "ALTER TABLE quality.source_tables OWNER TO app",
        "ALTER TABLE quality.source_catalogs OWNER TO app",
        "ALTER TABLE quality.catalog_tables OWNER TO app",
        "ALTER TABLE quality.jobs OWNER TO app",
    ] {
        sqlx::query(sql).execute(&db.pool).await.unwrap();
    }
    let app = PgPoolOptions::new()
        .max_connections(2)
        .connect_with(options)
        .await
        .unwrap();
    (db, app)
}

/// A mapping of `loans` reading `from` (a `from:` line, or nothing).
fn loans_from(from: &str) -> quality::mapping::Mapping {
    quality::mapping::Mapping::parse(&format!(
        "dataset: loans\nsource: loans\n{from}fields:\n  Id: {{ column: loan_id, type: text }}\n"
    ))
    .unwrap()
}

/// Ruling 68: a prepare's or an extract's columns are those the source's
/// latest listing gives its mapped table, with Trino's type names.
#[tokio::test]
async fn the_mapped_tables_columns_come_from_the_sources_listing() {
    use quality::job_inputs::source_columns;
    let (_db, app) = listings_db().await;
    let mapping = loans_from;
    let mapped = mapping("from: { source: core, table: public.loans }\n");
    assert_eq!(
        source_columns(&app, &mapping("")).await,
        Err(FactsError::Refused("mapping_has_no_source"))
    );
    sqlx::query(
        "INSERT INTO quality.sources (name, driver, secrets) VALUES ('core', 'postgres', 'x')",
    )
    .execute(&app)
    .await
    .unwrap();
    assert_eq!(
        source_columns(&app, &mapped).await,
        Err(FactsError::Refused("source_not_listed"))
    );
    let listing: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO quality.jobs (kind, parameters) VALUES ('tables', '{\"source\": \"core\"}')
         RETURNING id",
    )
    .fetch_one(&app)
    .await
    .unwrap();
    assert_eq!(
        source_columns(&app, &mapped).await,
        Err(FactsError::Refused("source_listing")),
        "a listing under way is waited for"
    );
    sqlx::query("UPDATE quality.jobs SET state = 'failed' WHERE id = $1")
        .bind(listing)
        .execute(&app)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO quality.source_tables (source, job, asked_at, tables) VALUES ('core', \
         gen_random_uuid(), now(), '[{\"schema\": \"public\", \"name\": \"loans\", \"columns\": \
         [{\"name\": \"loan_id\", \"data_type\": \"varchar(20)\"}, \
          {\"name\": \"amount\", \"data_type\": \"decimal(12,2)\"}]}]'::jsonb)",
    )
    .execute(&app)
    .await
    .unwrap();
    assert_eq!(
        source_columns(&app, &mapped).await.unwrap(),
        [
            ("loan_id".to_string(), "varchar(20)".to_string()),
            ("amount".to_string(), "decimal(12,2)".to_string())
        ]
    );
    // Trino lowercases names: the source's own case still finds the table.
    assert_eq!(
        source_columns(
            &app,
            &mapping("from: { source: core, table: PUBLIC.Loans }\n")
        )
        .await
        .unwrap()
        .len(),
        2
    );
    assert_eq!(
        source_columns(
            &app,
            &mapping("from: { source: core, table: other.loans }\n")
        )
        .await,
        Err(FactsError::Refused("source_table_not_listed"))
    );
    // A column a field reads that the source no longer lists fails the
    // job rather than load the field empty (ruling of 2026-12-07).
    let gone = quality::mapping::Mapping::parse(
        "dataset: loans\nsource: loans\nfrom: { source: core, table: public.loans }\nfields:\n  \
         Id: { column: loan_id, type: text }\n  Name: { column: Borrower, type: text }\n",
    )
    .unwrap();
    assert_eq!(
        source_columns(&app, &gone).await,
        Err(FactsError::Refused("source_column_gone"))
    );
    let listed = [("loan_id".to_string(), "varchar(20)".to_string())];
    assert_eq!(
        quality::job_inputs::gone_columns(&gone, &listed),
        ["Borrower"]
    );
}

/// Decision 0108: a full name reads its database's listing: the source's
/// own (in any case), or another database's once opened or mapped.
#[tokio::test]
async fn a_full_name_reads_its_databases_listing() {
    use quality::job_inputs::source_columns;
    let (_db, app) = listings_db().await;
    for sql in [
        "INSERT INTO quality.sources (name, driver, secrets, fields) \
         VALUES ('core', 'postgres', 'x', '{\"database\": \"Core\"}')",
        "INSERT INTO quality.source_tables (source, job, asked_at, tables) VALUES ('core', \
         gen_random_uuid(), now(), '[{\"schema\": \"public\", \"name\": \"loans\", \"columns\": \
         [{\"name\": \"loan_id\", \"data_type\": \"varchar(20)\"}, \
          {\"name\": \"amount\", \"data_type\": \"decimal(12,2)\"}]}]'::jsonb)",
    ] {
        sqlx::query(sql).execute(&app).await.unwrap();
    }
    let full = |db: &str| {
        loans_from(&format!(
            "from: {{ source: core, table: {db}.public.loans }}\n"
        ))
    };
    assert_eq!(source_columns(&app, &full("core")).await.unwrap().len(), 2);
    assert_eq!(
        source_columns(&app, &full("ledger")).await,
        Err(FactsError::Refused("source_database_not_listed"))
    );
    let key = quality::source_catalog::key_of(&app, "core", Some("Ledger"), true)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(key, "core__ledger");
    assert_eq!(
        source_columns(&app, &full("ledger")).await,
        Err(FactsError::Refused("source_not_listed")),
        "opened, not listed yet"
    );
    sqlx::query(
        "INSERT INTO quality.catalog_tables (key, job, asked_at, tables) VALUES ('core__ledger', \
         gen_random_uuid(), now(), '[{\"schema\": \"public\", \"name\": \"loans\", \"columns\": \
         [{\"name\": \"loan_id\", \"data_type\": \"varchar(20)\"}]}]'::jsonb)",
    )
    .execute(&app)
    .await
    .unwrap();
    assert_eq!(
        source_columns(&app, &full("LEDGER")).await.unwrap().len(),
        1
    );
}

/// Step 22's backfill: a retained cut's facts come from the commit its
/// manifest names, with the snapshots it recorded.
#[tokio::test]
async fn a_backfill_reads_the_cuts_manifest_and_the_catalog_at_its_commit() {
    use quality::job_inputs::{backfill_facts, RecordedSnapshots};
    use quality::manifest::ManifestStore;

    struct AtCommit;
    #[async_trait]
    impl Catalog for AtCommit {
        async fn snapshot(&self, _: &str) -> Result<Option<CatalogSnapshot>, String> {
            Err("not main".into())
        }
        async fn mappings(&self) -> Result<Vec<DatasetMapping>, String> {
            Ok(vec![])
        }
        async fn snapshot_at(
            &self,
            dataset: &str,
            commit: &str,
        ) -> Result<Option<CatalogSnapshot>, String> {
            Files(RULES).snapshot(dataset).await.map(|s| {
                s.map(|s| CatalogSnapshot {
                    commit: commit.into(),
                    ..s
                })
            })
        }
    }
    struct Manifests;
    #[async_trait]
    impl ManifestStore for Manifests {
        async fn put_once(&self, _: &str, _: &str, _: Vec<u8>) -> Result<bool, String> {
            Ok(false)
        }
        async fn get(&self, _: &str, key: &str) -> Result<Option<Vec<u8>>, String> {
            Ok((key == "manifests/loans.json").then(|| {
                serde_json::json!({
                    "format": 1, "job": "0b9c6a1e-0000-4000-8000-000000000021",
                    "dataset": "loans", "cut": "2026-10-31",
                    "reported_at": "2026-11-01T00:00:00Z", "duration_ms": 1, "records": 3,
                    "catalog_commit": "abc123", "compiler": "t", "files": [],
                    "snapshots": [
                        {"dataset": "loans", "snapshot": "77", "layer": "silver"},
                        {"dataset": "loans", "snapshot": "55"}
                    ],
                    "rules": []
                })
                .to_string()
                .into_bytes()
            }))
        }
    }

    let (_db, app) = app_db().await;
    let cut = day("2026-10-31");
    let refused = backfill_facts(&app, &AtCommit, &Manifests, "loans", cut).await;
    assert_eq!(refused.unwrap_err(), FactsError::Refused("no_manifest"));
    sqlx::query(
        "INSERT INTO quality.run_summary (dataset, cut, job_id, records, duration_ms, rules_commit, manifest)
         VALUES ('loans', DATE '2026-10-31', gen_random_uuid(), 3, 1, 'abc123', 'manifests/loans.json')",
    )
    .execute(&app)
    .await
    .unwrap();
    let (f, at) = backfill_facts(&app, &AtCommit, &Manifests, "loans", cut)
        .await
        .unwrap();
    assert_eq!(f.commit, "abc123");
    assert_eq!(f.rules.len(), 1);
    assert_eq!(
        at,
        RecordedSnapshots {
            silver: Some(77),
            bronze: Some(55)
        }
    );
}

/// `tx` loads incrementally by `Day` over a 10-day window (decision 0109).
struct Incremental;

const TX: &str = "dataset: tx\nsource: tx\n\
                  from: { source: sqlserver, table: dbo.tx, window: { field: Day, days: 10 }, \
                  load: { strategy: incremental, overlap_days: 2 } }\nfields:\n  \
                  Code: { column: code, type: text }\n  \
                  Day: { column: fecha, type: date }\n";

#[async_trait]
impl Catalog for Incremental {
    async fn snapshot(&self, dataset: &str) -> Result<Option<CatalogSnapshot>, String> {
        Ok((dataset == "tx").then(|| CatalogSnapshot {
            commit: "c0ffee".into(),
            mapping: TX.into(),
            rules: vec![RulesSource {
                file: "r.yaml".into(),
                yaml: RULES.replace("loans", "tx"),
            }],
            others: Vec::new(),
        }))
    }

    async fn mappings(&self) -> Result<Vec<DatasetMapping>, String> {
        Ok(Vec::new())
    }
}

/// Decision 0109: an incremental cut is read across its loads, each day
/// from the latest load that read it; a load with no range (a snapshot's)
/// read its whole window.
#[tokio::test]
async fn an_incremental_cut_is_read_across_its_loads() {
    use quality::load_window::{loaded, next_range, Loaded};
    let (_db, app) = app_db().await;
    let job = |n: u8| format!("0b9c6a1e-0000-4000-8000-0000000000{n:02}");
    for (cut, n) in [("2026-11-23", 1), ("2026-11-30", 2), ("2026-12-07", 3)] {
        sqlx::query(
            "INSERT INTO quality.cuts (dataset, cut, extract_job, due_at)
             VALUES ('tx', $1::date, $2::uuid, now())",
        )
        .bind(cut)
        .bind(job(n))
        .execute(&app)
        .await
        .unwrap();
    }
    let m = quality::mapping::Mapping::parse(TX).unwrap();
    let inc = m.incremental().unwrap();
    // The first cut was a snapshot (no range); the next ones read from
    // the last load less two days.
    for (cut, n) in [("2026-11-30", 2), ("2026-12-07", 3)] {
        let previous = loaded(&app, "tx", day(cut), 10).await.unwrap();
        let range = next_range(day(cut), &inc, &previous);
        quality::load_window::record(&app, job(n).parse().unwrap(), "tx", day(cut), &[range])
            .await
            .unwrap();
    }
    let ranges: Vec<(NaiveDate, NaiveDate)> =
        sqlx::query_as("SELECT first, until FROM quality.load_ranges ORDER BY cut")
            .fetch_all(&app)
            .await
            .unwrap();
    assert_eq!(
        ranges,
        [
            (day("2026-11-21"), day("2026-11-30")),
            (day("2026-11-28"), day("2026-12-07"))
        ]
    );
    let f = evaluate_facts(&app, &Incremental, "tx", day("2026-12-07"))
        .await
        .unwrap();
    let across = f.across.unwrap();
    assert_eq!(
        (across.field.as_str(), across.column.as_str()),
        ("Day", "fecha")
    );
    let l = |cut: &str, n: u8, first: &str, until: &str| Loaded {
        cut: day(cut),
        load: Some(job(n)),
        first: day(first),
        until: day(until),
    };
    assert_eq!(
        across.pieces,
        [
            l("2026-11-30", 2, "2026-11-27", "2026-11-28"),
            l("2026-12-07", 3, "2026-11-28", "2026-12-07"),
        ]
    );
    let snapshot = evaluate_facts(&app, &Files(RULES), "loans", day("2026-12-07")).await;
    assert!(snapshot.is_err() || snapshot.unwrap().across.is_none());
}

struct KeyedCatalog;

const TX_CDC: &str = "dataset: tx\nsource: tx\nkey: [Id]\n\
                      from: { source: sqlserver, table: dbo.tx, load: { strategy: cdc } }\n\
                      fields:\n  Id: { column: id, type: number }\n  \
                      Code: { column: code, type: text }\n";

#[async_trait]
impl Catalog for KeyedCatalog {
    async fn snapshot(&self, dataset: &str) -> Result<Option<CatalogSnapshot>, String> {
        Ok((dataset == "tx").then(|| CatalogSnapshot {
            commit: "c0ffee".into(),
            mapping: TX_CDC.into(),
            rules: vec![RulesSource {
                file: "r.yaml".into(),
                yaml: RULES.replace("loans", "tx"),
            }],
            others: Vec::new(),
        }))
    }

    async fn mappings(&self) -> Result<Vec<DatasetMapping>, String> {
        Ok(Vec::new())
    }
}

/// Decision 0109: a `cdc` cut is read by key across the loads from its
/// last whole one; once a whole read is the newest, maintain retires the
/// loads before it.
#[tokio::test]
async fn a_keyed_cut_is_read_across_the_loads_since_its_last_whole_one() {
    use quality::load_keyed::{loaded, record, KeyedRead};
    let (_db, app) = app_db().await;
    let job = |n: u8| format!("0b9c6a1e-0000-4000-8000-0000000001{n:02}");
    let cuts = [("2026-11-30", 1), ("2026-12-07", 2), ("2026-12-14", 3)];
    for (cut, n) in cuts {
        sqlx::query(
            "INSERT INTO quality.cuts (dataset, cut, extract_job, due_at, state)
             VALUES ('tx', $1::date, $2::uuid, now(), 'done')",
        )
        .bind(cut)
        .bind(job(n))
        .execute(&app)
        .await
        .unwrap();
    }
    let reads = [
        KeyedRead::Whole { to: Some(5) },
        KeyedRead::Changes { from: 5, to: 9 },
        KeyedRead::Changes { from: 9, to: 12 },
    ];
    for ((cut, n), read) in cuts.iter().zip(reads) {
        record(&app, job(*n).parse().unwrap(), ("tx", day(cut)), read)
            .await
            .unwrap();
    }
    let l = loaded(&app, "tx", day("2026-12-14")).await.unwrap();
    assert_eq!(
        l.iter()
            .map(|l| (l.whole, l.to_version))
            .collect::<Vec<_>>(),
        [(true, Some(5)), (false, Some(9)), (false, Some(12))]
    );
    let f = evaluate_facts(&app, &KeyedCatalog, "tx", day("2026-12-14"))
        .await
        .unwrap();
    let across = f.across.unwrap();
    assert_eq!(
        (across.key_fields, across.key_columns, across.deletions),
        (vec!["Id".to_string()], vec!["id".to_string()], true)
    );
    assert_eq!(across.column, "");
    // A date Trino writes, though no window reads it.
    assert!(across.pieces.iter().all(|p| p.first == day("2026-12-14")));
    assert_eq!(
        across.pieces.iter().map(|p| p.cut).collect::<Vec<_>>(),
        cuts.map(|(c, _)| day(c))
    );
    let m = quality::mapping::Mapping::parse(TX_CDC).unwrap();
    assert!(quality::maintain_run::retired(&app, "tx", &m)
        .await
        .unwrap()
        .is_empty());
    // The newest cut read whole: the two before it are no longer read.
    record(
        &app,
        job(3).parse().unwrap(),
        ("tx", day("2026-12-14")),
        KeyedRead::Whole { to: Some(12) },
    )
    .await
    .unwrap();
    assert_eq!(
        quality::maintain_run::retired(&app, "tx", &m)
            .await
            .unwrap(),
        [
            ("2026-11-30".to_string(), job(1)),
            ("2026-12-07".to_string(), job(2))
        ]
    );
}

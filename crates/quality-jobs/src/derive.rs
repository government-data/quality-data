//! A `derive` job's bundle (decision 0090, points 2, 5.3 and 8.5): a cut's
//! silver from its accepted bronze load, every field typed as mapped, the
//! entity's key normalized, the derivation's digest in `_mapping` and the
//! bronze load in `_load`; one `INSERT`, as the dataset's extract user,
//! which writes both layers (point 7.2). Bronze is pinned to its snapshot
//! when the job starts. Silver's rows of the same cut and load are removed
//! first, after a count through `job_counts`, so a derive can run again
//! for a cut and leave one copy (ruling of 2026-12-01 on finding (2)).
//! Silver's columns are read back last, as an extract reads bronze's: the
//! console's column masks name every one (the ruling of 2026-12-20).

use std::collections::BTreeMap;

use quality::bundle::{Bundle, Expect};
use quality::layers::SilverDerivation;
use quality::mapping::{same_name, Mapping};
use quality_rules_trino as trino;
use quality_rules_trino::{Cut, TablePath};

use crate::evaluate::{pin, source_class};
use crate::steps::Steps;
use crate::{CompileError, Job};

/// What a derive reads: the mapping at the catalog's `main`, the dataset's
/// two tables, the cut's accepted load and bronze's column types.
#[derive(Debug, Clone)]
pub struct DeriveInput<'a> {
    pub mapping: &'a Mapping,
    pub bronze: TablePath,
    pub silver: TablePath,
    /// The cut's accepted bronze load: its extraction's run.
    pub load: &'a str,
    /// Bronze's columns and their Trino types, as the source's listing
    /// gives them; a number listed as such drops a text's `.0` (0061).
    pub bronze_types: &'a BTreeMap<String, String>,
}

/// The statement reading silver's columns back, as
/// [`quality::job_inputs::silver_columns`] finds it.
const SILVER_COLUMNS: &str = quality::job_inputs::SILVER_COLUMNS;

/// The statement counting a load's rows not wholly derived.
const NOT_DERIVED: &str = "not_derived";

/// The placeholder bronze's snapshot fills.
const BRONZE_PIN: &str = "bronze_snapshot";

/// The derive's bundle: the run's earlier counts removed, bronze pinned,
/// silver's earlier rows of the load counted and removed, then the insert.
pub fn derive(job: &Job<'_>, input: &DeriveInput<'_>) -> Result<Bundle, CompileError> {
    let dataset = job.dataset()?;
    let cut =
        Cut::parse(job.cut.ok_or(CompileError::Incomplete("cut"))?).map_err(trino::Error::from)?;
    let mut steps = Steps::default();
    steps.count_then_delete(
        "counts",
        trino::run_counts(dataset, job.run)?,
        trino::delete_run_counts(dataset, job.run)?,
    );
    let from = pin(
        &mut steps,
        &input.bronze,
        BRONZE_PIN,
        &cut,
        Some(input.load),
        None,
    )?;
    let earlier = trino::load_rows(&input.silver, &cut, input.load)?;
    let after = steps.bare_count(dataset, job.run, "earlier_silver", &earlier)?;
    steps.delete_after(
        "earlier_silver".into(),
        trino::delete_load(&input.silver, &cut, input.load)?,
        after,
    );
    let class = |column: &str| {
        let listed = input
            .bronze_types
            .iter()
            .find(|(n, _)| same_name(column, n))
            .map_or("varchar", |(_, t)| t.as_str());
        source_class(listed)
    };
    let digest = SilverDerivation::of(input.mapping, class).digest();
    // A files dataset's rows keep their provenance in silver too (decision
    // 0114, point 5): a cut reads each file's rows by it.
    let provenance = input.bronze_types.keys().any(|n| n == "_file");
    let insert = trino::derive_silver_with(
        &input.silver,
        input.mapping,
        (&from, &cut),
        (input.load, &digest),
        class,
        provenance,
    )?;
    steps.insert("silver".into(), insert);
    // Rows whose derived fields could not all be derived (decision 0114,
    // amendment of 2026-12-27, ruling 7), counted for the cut.
    if !input.mapping.derived.is_empty() {
        steps.watch_count(
            NOT_DERIVED,
            trino::not_derived_count(&input.silver, &cut, input.load)?,
        );
    }
    steps.job_read(
        SILVER_COLUMNS.into(),
        trino::table_columns(&input.silver)?,
        Expect::Rows {
            columns: vec![
                ("column_name".into(), "varchar".into()),
                ("data_type".into(), "varchar".into()),
            ],
            max_rows: crate::extract::MAX_COLUMNS,
        },
    );
    Ok(job.bundle(steps))
}

#[cfg(test)]
mod tests {
    use super::*;
    use quality::bundle::RunAs;

    const LOAD: &str = "0b9c6a1e-0000-4000-8000-000000000005";

    fn path(ns: &str) -> TablePath {
        TablePath {
            catalog: "lake".into(),
            namespace: ns.into(),
            table: "loans".into(),
        }
    }

    #[test]
    fn a_derive_pins_bronze_replaces_its_loads_silver_and_inserts_once() {
        let mapping = Mapping::parse(
            "dataset: loans\nsource: loans\nfields:\n  \
             Code: { column: code, type: text }\n  Amount: { column: amount, type: number }\n",
        )
        .unwrap();
        let types = BTreeMap::from([("amount".to_string(), "decimal(12,2)".to_string())]);
        let input = DeriveInput {
            mapping: &mapping,
            bronze: path("loans_bronze"),
            silver: path("loans_silver"),
            load: LOAD,
            bronze_types: &types,
        };
        let job = Job {
            run: "0b9c6a1e-0000-4000-8000-0000000000d1",
            kind: "derive",
            dataset: Some("loans"),
            cut: Some("2026-10-31"),
            attempt: 1,
            run_seq: None,
            catalog_commit: Some("c0ffee"),
        };
        let b = derive(&job, &input).unwrap();
        assert!(b.well_formed());
        let ids: Vec<&str> = b.statements.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "counts_rows",
                "counts",
                "bronze_snapshot",
                "earlier_silver_count",
                "earlier_silver_rows",
                "earlier_silver",
                "silver",
                "silver_columns"
            ]
        );
        let columns = &b.statements[7];
        assert_eq!(columns.run_as, RunAs::Job);
        assert!(columns.sql.contains("table_schema = 'loans_silver'"));
        let pin = &b.statements[2];
        assert_eq!(pin.run_as, RunAs::Report);
        assert!(pin.sql.contains("\"loans_bronze\".\"loans$refs\""));
        let earlier = &b.statements[5];
        assert_eq!(
            earlier.only_if_rows.as_ref().unwrap().after,
            "earlier_silver_rows"
        );
        assert!(earlier
            .sql
            .starts_with("DELETE FROM \"lake\".\"loans_silver\".\"loans\""));
        assert!(earlier.sql.ends_with(&format!("_load = '{LOAD}'")));
        let insert = &b.statements[6];
        assert_eq!(insert.run_as, RunAs::Job);
        assert!(insert
            .sql
            .starts_with("INSERT INTO \"lake\".\"loans_silver\".\"loans\""));
        assert!(insert.sql.contains("FOR VERSION AS OF {{bronze_snapshot}}"));
        assert!(insert.sql.contains(&format!(
            "WHERE cut = DATE '2026-10-31' AND _load = '{LOAD}'"
        )));
        assert!(insert
            .sql
            .contains(&format!("DATE '2026-10-31', '{LOAD}' FROM (SELECT ")));
        assert!(!b.statements.iter().any(|s| s.reads_source));
        assert_eq!(b.placeholders.len(), 1);
        assert_eq!(
            derive(&Job { cut: None, ..job }, &input),
            Err(CompileError::Incomplete("cut"))
        );
    }

    #[test]
    fn the_digest_follows_bronzes_types() {
        let mapping = Mapping::parse(
            "dataset: loans\nsource: loans\nfields:\n  Amount: { column: amount, type: text }\n",
        )
        .unwrap();
        let digest = |ty: &str| {
            let types = BTreeMap::from([("amount".to_string(), ty.to_string())]);
            let input = DeriveInput {
                mapping: &mapping,
                bronze: path("loans_bronze"),
                silver: path("loans_silver"),
                load: LOAD,
                bronze_types: &types,
            };
            let job = Job {
                run: "r",
                kind: "derive",
                dataset: Some("loans"),
                cut: Some("2026-10-31"),
                attempt: 1,
                run_seq: None,
                catalog_commit: None,
            };
            let b = derive(&job, &input).unwrap();
            let insert = b.statements.iter().find(|s| s.id == "silver").unwrap();
            insert.sql.clone()
        };
        assert_ne!(digest("bigint"), digest("varchar(10)"));
    }
}

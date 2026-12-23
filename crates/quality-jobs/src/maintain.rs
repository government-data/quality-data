//! A `maintain` job's bundle (decision 0090, point 6.5; rulings 122 to
//! 125), on the maintenance catalog as the job's own user:
//!
//! - a dataset's (`job_maint_<d>`): each cut accepted since the last run
//!   has its bronze and silver partitions optimized; each superseded load
//!   is counted, then its partitions deleted when it has rows; each old
//!   run's scratch rows are counted, then deleted when there are some;
//! - gold's (`job_maint_gold`, no dataset): each dataset's partitions of
//!   gold's tables optimized, by cut where a table is partitioned by cut,
//!   each under its table's lock.

use std::collections::BTreeMap;

use quality::bundle::Bundle;
use quality::layers_bucket::{relocate, Catalogs, Placement};
use quality::maintain_run::MaintainFacts;
use quality_rules_trino::{self as trino, Cut, TablePath, DETAILS, REMEDIATION_SLAS, RUN_SUMMARY};

use crate::steps::Steps;
use crate::{CompileError, Job};

/// A dataset's `maintain`: its two tables, named on the maintenance
/// catalog, and what PostgreSQL says to do.
#[derive(Debug, Clone)]
pub struct MaintainInput<'a> {
    pub bronze: TablePath,
    /// `None` for a dataset read from bronze (decision 0061, point 2).
    pub silver: Option<TablePath>,
    pub facts: &'a MaintainFacts,
}

fn cut(date: &str) -> Result<Cut, CompileError> {
    Ok(Cut::parse(date).map_err(trino::Error::from)?)
}

fn on_maint(t: &TablePath) -> TablePath {
    TablePath {
        catalog: trino::MAINT_CATALOG.to_owned(),
        ..t.clone()
    }
}

/// A dataset's `maintain`: `bronze_<n>`/`silver_<n>` (optimize),
/// `load_<n>_bronze`/`load_<n>_silver` (each after its `_rows`), and
/// `scratch_<n>` (after its `_rows`).
pub fn maintain(job: &Job<'_>, input: &MaintainInput<'_>) -> Result<Bundle, CompileError> {
    job.dataset()?;
    let mut layers = vec![("bronze", on_maint(&input.bronze))];
    if let Some(silver) = &input.silver {
        layers.push(("silver", on_maint(silver)));
    }
    let mut steps = Steps::default();
    for (i, (_, date)) in input.facts.cuts.iter().enumerate() {
        let c = cut(date)?;
        for (layer, t) in &layers {
            steps.optimize(
                format!("{layer}_{}", i + 1),
                trino::optimize_cut(t, &c)?,
                None,
            );
        }
    }
    for (i, (date, load)) in input.facts.superseded.iter().enumerate() {
        let c = cut(date)?;
        for (layer, t) in &layers {
            steps.job_count_then_delete(
                &format!("load_{}_{layer}", i + 1),
                trino::count_load(t, &c, load)?,
                trino::delete_load(t, &c, load)?,
            );
        }
    }
    for (i, run) in input.facts.scratch_runs.iter().enumerate() {
        steps.job_count_then_delete(
            &format!("scratch_{}", i + 1),
            trino::count_scratch(run)?,
            trino::delete_scratch(run)?,
        );
    }
    Ok(job.bundle(steps))
}

/// Gold's `maintain`: per dataset with accepted cuts, `run_summary`,
/// `remediation_slas` and `job_counts` once (partitioned by dataset), and
/// each detail table once per cut (partitioned by cut too).
pub fn maintain_gold(
    job: &Job<'_>,
    facts: &MaintainFacts,
    buckets: &BTreeMap<String, Catalogs>,
) -> Result<Bundle, CompileError> {
    if job.dataset.is_some() {
        return Err(CompileError::Incomplete("no_dataset"));
    }
    let mut steps = Steps::default();
    let mut n = 0;
    // A dataset's gold rows are in its bucket's gold (decision 0114,
    // layers per bucket): optimized there, locked by that table's name.
    let mut add = |steps: &mut Steps, table: &str, dataset: &str, c: Option<&Cut>| {
        n += 1;
        let own = buckets
            .get(dataset)
            .cloned()
            .unwrap_or_else(Catalogs::platform);
        let lock = Some(format!("{}.quality_gold.{table}", own.lake));
        let place = Placement {
            own,
            others: BTreeMap::new(),
        };
        trino::optimize_gold(table, dataset, c).map(|s| {
            let s = trino::Statement {
                sql: relocate(&s.sql, &place),
            };
            steps.optimize(format!("gold_{n}"), s, lock)
        })
    };
    let mut datasets: Vec<&str> = facts.cuts.iter().map(|(d, _)| d.as_str()).collect();
    datasets.sort_unstable();
    datasets.dedup();
    for d in datasets {
        for table in [RUN_SUMMARY.name, REMEDIATION_SLAS.name, "job_counts"] {
            add(&mut steps, table, d, None)?;
        }
        for (_, date) in facts.cuts.iter().filter(|(x, _)| x == d) {
            let c = cut(date)?;
            for t in DETAILS {
                add(&mut steps, t.name, d, Some(&c))?;
            }
        }
    }
    Ok(job.bundle(steps))
}

#[cfg(test)]
mod tests {
    use super::*;
    use quality::bundle::{Expect, RunAs};

    fn job(dataset: Option<&str>) -> Job<'_> {
        Job {
            run: "0b9c6a1e-0000-4000-8000-000000000122",
            kind: "maintain",
            dataset,
            cut: None,
            attempt: 1,
            run_seq: None,
            catalog_commit: None,
        }
    }

    fn lake(ns: &str, t: &str) -> TablePath {
        TablePath {
            catalog: "lake".into(),
            namespace: ns.into(),
            table: t.into(),
        }
    }

    fn date(d: u32) -> String {
        format!("2026-10-{d:02}")
    }

    #[test]
    fn a_datasets_maintain_optimizes_its_cuts_then_clears_what_is_superseded() {
        let facts = MaintainFacts {
            cuts: vec![("loans".into(), date(30)), ("loans".into(), date(31))],
            superseded: vec![(date(31), "j1".into())],
            scratch_runs: vec!["r1".into()],
        };
        let input = MaintainInput {
            bronze: lake("loans_bronze", "loans"),
            silver: Some(lake("loans_silver", "loans")),
            facts: &facts,
        };
        let b = maintain(&job(Some("loans")), &input).unwrap();
        let ids: Vec<&str> = b.statements.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "bronze_1",
                "silver_1",
                "bronze_2",
                "silver_2",
                "load_1_bronze_rows",
                "load_1_bronze",
                "load_1_silver_rows",
                "load_1_silver",
                "scratch_1_rows",
                "scratch_1"
            ]
        );
        assert!(b
            .statements
            .iter()
            .all(|s| s.sql.contains("\"lake_maint\".")));
        // The scratch rows are every evaluate's: their delete holds the
        // table's lock; the dataset's own layers need none.
        assert!(b.statements.iter().all(|s| s.run_as == RunAs::Job));
        let locked: Vec<(&str, &str)> = b
            .statements
            .iter()
            .filter_map(|s| Some((s.id.as_str(), s.lock.as_deref()?)))
            .collect();
        assert_eq!(
            locked,
            [("scratch_1", "lake_qd_lake.quality_scratch.record_icd")]
        );
        assert!(
            matches!(&b.statements[0].expects, Expect::Rows { columns, .. }
            if columns[0].0 == "metric_name")
        );
        assert_eq!(
            b.statements[5]
                .only_if_rows
                .as_ref()
                .map(|o| o.after.as_str()),
            Some("load_1_bronze_rows")
        );
        assert!(b.statements[5].sql.ends_with("AND _load = 'j1'"));
        assert!(maintain(&job(None), &input).is_err());
    }

    #[test]
    fn a_dataset_without_silver_maintains_bronze_only() {
        let facts = MaintainFacts {
            cuts: vec![("loans".into(), date(31))],
            superseded: vec![(date(31), "j1".into())],
            scratch_runs: vec![],
        };
        let input = MaintainInput {
            bronze: lake("loans_bronze", "loans"),
            silver: None,
            facts: &facts,
        };
        let b = maintain(&job(Some("loans")), &input).unwrap();
        let ids: Vec<&str> = b.statements.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["bronze_1", "load_1_bronze_rows", "load_1_bronze"]);
    }

    #[test]
    fn golds_maintain_optimizes_each_datasets_partitions_under_their_locks() {
        let facts = MaintainFacts {
            cuts: vec![("loans".into(), date(31))],
            ..MaintainFacts::default()
        };
        let b = maintain_gold(&job(None), &facts, &BTreeMap::new()).unwrap();
        assert_eq!(b.statements.len(), 3 + DETAILS.len());
        assert_eq!(
            b.statements[0].lock.as_deref(),
            Some("lake_qd_lake.quality_gold.run_summary")
        );
        let detail = &b.statements[3];
        assert!(detail
            .sql
            .ends_with("WHERE dataset = 'loans' AND cut = DATE '2026-10-31'"));
        assert_eq!(
            detail.lock,
            Some(format!("lake_qd_lake.quality_gold.{}", DETAILS[0].name))
        );
        assert!(maintain_gold(&job(Some("loans")), &facts, &BTreeMap::new()).is_err());
        assert!(
            maintain_gold(&job(None), &MaintainFacts::default(), &BTreeMap::new())
                .unwrap()
                .statements
                .is_empty()
        );
    }

    #[test]
    fn a_bucketed_dataset_s_gold_is_optimized_in_its_bucket() {
        let facts = MaintainFacts {
            cuts: vec![("loans".into(), date(31)), ("cards".into(), date(31))],
            ..MaintainFacts::default()
        };
        let buckets: BTreeMap<String, Catalogs> =
            [("loans".to_string(), Catalogs::of(Some("datos-a")).unwrap())].into();
        let b = maintain_gold(&job(None), &facts, &buckets).unwrap();
        for s in &b.statements {
            let lock = s.lock.as_deref().unwrap();
            if s.sql.contains("'loans'") {
                assert!(s.sql.contains("\"lake_maint_datos_a\".\"quality_gold\""));
                assert!(lock.starts_with("lake_datos_a.quality_gold."));
            } else {
                assert!(s.sql.contains("\"lake_maint_qd_lake\".\"quality_gold\""));
                assert!(lock.starts_with("lake_qd_lake.quality_gold."));
            }
        }
    }
}

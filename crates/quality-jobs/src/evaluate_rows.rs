//! The evaluate's rows besides the rules' and the charts' (decision 0090):
//! the findings with their groups and queues, the drift variables'
//! percentiles and outliers, and the reads the report hands back to the
//! core's index (ruling 76).

use quality::bundle::Expect;
use quality::mapping::FieldRole;
use quality_rules_trino as trino;
use quality_rules_trino::{Cut, IcdRule, Method, Run, RUN_SUMMARY};

use crate::evaluate::{detail, part_name, EvaluateInput};
use crate::steps::Steps;
use crate::CompileError;

/// The statements whose rows the report hands back to the core's index
/// (ruling 76): the run's summary, then each of `quality::index_rows`'
/// tables, as the report user.
pub const INDEX_SUMMARY: &str = "index_run_summary";
pub const INDEX_RULES: &str = "index_rule_results";

pub(crate) fn index_reads(steps: &mut Steps, run: &Run<'_>) -> Result<(), CompileError> {
    let bigint = |n: &str| (n.to_string(), "bigint".to_string());
    steps.read(
        INDEX_SUMMARY.into(),
        trino::run_read(RUN_SUMMARY.name, run, &["records", "duration_ms"])?,
        Expect::Rows {
            columns: vec![bigint("records"), bigint("duration_ms")],
            max_rows: 1,
        },
    );
    for t in quality::index_rows::INDEX_TABLES {
        let names: Vec<&str> = t.columns.iter().map(|(n, _)| *n).collect();
        steps.read(
            t.statement(),
            trino::run_read(t.name, run, &names)?,
            Expect::Rows {
                columns: t
                    .columns
                    .iter()
                    .map(|(n, ty)| ((*n).to_string(), ty.trino().to_string()))
                    .collect(),
                max_rows: t.max_rows,
            },
        );
    }
    Ok(())
}

/// The run's findings over the scratch rows (`findings`, `findings_2`, …
/// by consecutive rules), their groups, then the
/// queues against the previous cut's current run, then the owners'
/// charts over them (decision 0098).
pub(crate) fn findings(
    steps: &mut Steps,
    run: &Run<'_>,
    input: &EvaluateInput<'_>,
    icd: &[IcdRule],
    silver: &str,
    previous: Option<&Cut>,
) -> Result<(), CompileError> {
    let before = previous
        .map(|p| trino::previous_findings(run.dataset, p))
        .transpose()?;
    let rows = |t: &str, body: trino::Statement| trino::insert(detail(t), run, &body);
    let parts = trino::findings_parts(
        run.run_id,
        input.mapping,
        icd,
        before.as_ref().map(trino::GoldFindings::relations),
        run.cut,
    )?;
    for (n, part) in parts.into_iter().enumerate() {
        steps.insert(part_name("findings", n), rows("findings", part)?);
    }
    let now = trino::run_findings(run)?;
    let g = trino::finding_groups(run.run_id, input.mapping, &now.findings)?;
    steps.insert("finding_groups".into(), rows("finding_groups", g)?);
    let q = trino::queues(
        input.mapping,
        now.relations(),
        before.as_ref().map(trino::GoldFindings::relations),
    )?;
    steps.insert("queue_findings".into(), rows("queue_findings", q)?);
    crate::evaluate_owners::owners(steps, run, input, silver, previous)
}

/// Each drift variable's percentiles by the one method its distinct count
/// picks (both in the bundle, each after its guard), then the outliers.
pub(crate) fn distribution(
    steps: &mut Steps,
    run: &Run<'_>,
    silver: &str,
    input: &EvaluateInput<'_>,
) -> Result<(), CompileError> {
    let table = detail("distribution_checks");
    let drift = input
        .mapping
        .fields
        .iter()
        .filter(|(_, f)| f.value.roles.contains(&FieldRole::Drift));
    for (i, (name, _)) in drift.enumerate() {
        for (m, method) in [("window", Method::Window), ("bracket", Method::Bracket)] {
            let id = format!("drift_{i}_{m}");
            let guard = trino::percentile_guard(silver, name, input.exact_sort_limit, method)?;
            let after = steps.bare_count(run.dataset, run.run_id, &id, &guard)?;
            let row = trino::percentile_row(silver, name, method)?;
            steps.insert_after(id, trino::insert(table, run, &row)?, after);
        }
    }
    let outliers = trino::outlier_rows(silver, input.mapping)?;
    steps.insert("outliers".into(), trino::insert(table, run, &outliers)?);
    Ok(())
}

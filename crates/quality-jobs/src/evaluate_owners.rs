//! The owners' chart rows of an evaluate (decision 0098, point 3): on a
//! client dataset whose mapping marks its `owner` field, the score, what
//! to fix first, the timeline and the records to correct, over the run's
//! findings and the previous cut's; on the owners' dataset, the groups (its directory is read by
//! a step of its own, `directory`, decision 0098 ruling 8). Nothing on any
//! other.

use quality_rules_trino as trino;
use quality_rules_trino::{Cut, OwnerFindings, Run};

use quality::bundle::Expect;
use quality::campaigns::progress;

use crate::evaluate::{detail, EvaluateInput};
use crate::steps::Steps;
use crate::CompileError;

/// After the findings and before the scratch rows go: the score and the
/// fields read them; the timeline reads the score just written.
pub(crate) fn owners(
    steps: &mut Steps,
    run: &Run<'_>,
    input: &EvaluateInput<'_>,
    silver: &str,
    previous: Option<&Cut>,
) -> Result<(), CompileError> {
    let rows = |t: &str, body: trino::Statement| trino::insert(detail(t), run, &body);
    if let Some(groups) = trino::owner_groups(silver, input.mapping)? {
        let t = "chart_owner_groups";
        steps.insert(t.into(), rows(t, groups)?);
    }
    if let Some(labels) = trino::owner_labels(input.mapping) {
        let t = "owner_labels";
        steps.insert(t.into(), rows(t, labels)?);
    }
    let before = previous
        .map(|p| trino::previous_findings(run.dataset, p))
        .transpose()?;
    let now = trino::run_findings(run)?;
    let findings = OwnerFindings {
        current: now.relations(),
        previous: before.as_ref().map(trino::GoldFindings::relations),
    };
    let mapping = input.mapping;
    let score = trino::owner_score(run, mapping, run.run_id, findings)?;
    let fields = trino::owner_fields(run, mapping, run.run_id, input.rules, now.relations())?;
    let timeline = trino::owner_timeline(run, mapping)?;
    let records = trino::owner_records(run, silver, mapping, now.relations())?;
    for (t, body) in [
        ("chart_owner_score", score),
        ("chart_owner_fields", fields),
        ("chart_owner_timeline", timeline),
        (trino::OWNER_RECORDS, records),
    ] {
        if let Some(body) = body {
            steps.insert(t.into(), rows(t, body)?);
        }
    }
    campaigns(steps, run, input, now.relations())
}

/// Each running campaign's progress over the owners' score just written
/// (decision 0098, point 8), then its rows read back for the core as the
/// report user, which reads gold: aggregates only, as the index's rows.
fn campaigns(
    steps: &mut Steps,
    run: &Run<'_>,
    input: &EvaluateInput<'_>,
    now: trino::Findings<'_>,
) -> Result<(), CompileError> {
    let t = "chart_campaign_progress";
    let mut any = false;
    for (i, c) in input.campaigns.iter().enumerate() {
        if let Some(body) = trino::campaign_progress(run, input.mapping, c, now)? {
            let row = trino::insert(detail(t), run, &body)?;
            steps.insert(format!("campaign_progress_{i}"), row);
            any = true;
        }
    }
    if any {
        let columns = progress::PROGRESS_COLUMNS
            .iter()
            .map(|(n, t)| ((*n).to_owned(), (*t).to_owned()))
            .collect();
        let expects = Expect::Rows {
            columns,
            max_rows: progress::MAX_PROGRESS_ROWS,
        };
        let read = trino::campaign_progress_read(run)?;
        steps.read(progress::PROGRESS_READ.into(), read, expects);
    }
    Ok(())
}

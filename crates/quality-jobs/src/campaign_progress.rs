//! A `campaign_progress` job: a campaign's numbers written at a cut
//! already evaluated (decision 0098, point 8). An evaluate writes them for
//! the campaigns running that day; a campaign approved or started after
//! the day's cuts would have none until the next cut (a week, on
//! Confiar's schedules), so its first e-mail went without numbers. This
//! job writes them again for the cut's current run, over that run's
//! findings and advisors' score: no lake read, no rule evaluated.

use quality::bundle::{Bundle, Expect};
use quality::campaigns::progress;
use quality::mapping::Mapping;
use quality_rules_trino as trino;
use quality_rules_trino::{CampaignScope, Cut, Run};

use crate::evaluate::detail;
use crate::steps::Steps;
use crate::{CompileError, Job};

/// The chart it writes.
const TABLE: &str = "chart_campaign_progress";

/// What the server read: the dataset's mapping, the cut's current
/// (evaluate or backfill) run and the campaigns running today over it.
#[derive(Debug, Clone)]
pub struct CampaignProgressInput<'a> {
    pub mapping: &'a Mapping,
    /// The run whose findings and score it reads and whose rows it writes.
    pub evaluated: &'a str,
    pub campaigns: &'a [CampaignScope],
}

/// The bundle: the evaluated run's campaign rows removed (every campaign:
/// they are all written again), each running campaign's rows, then read
/// back for the core as the report user.
pub fn campaign_progress(
    job: &Job<'_>,
    input: &CampaignProgressInput<'_>,
) -> Result<Bundle, CompileError> {
    let dataset = job.dataset()?;
    let cut = job.cut.ok_or(CompileError::Incomplete("cut"))?;
    let cut = Cut::parse(cut).map_err(trino::Error::from)?;
    let run = Run {
        dataset,
        cut: &cut,
        run_id: input.evaluated,
        run_seq: job.run_seq()?,
    };
    let mut steps = Steps::default();
    steps.count_then_delete(
        "run_campaign_progress",
        trino::run_rows(TABLE, &run)?,
        trino::delete_run(TABLE, &run)?,
    );
    let now = trino::run_findings(&run)?;
    for (i, c) in input.campaigns.iter().enumerate() {
        if let Some(body) = trino::campaign_progress(&run, input.mapping, c, now.relations())? {
            let row = trino::insert(detail(TABLE), &run, &body)?;
            steps.insert(format!("campaign_progress_{i}"), row);
        }
    }
    let columns = progress::PROGRESS_COLUMNS
        .iter()
        .map(|(n, t)| ((*n).to_owned(), (*t).to_owned()))
        .collect();
    let expects = Expect::Rows {
        columns,
        max_rows: progress::MAX_PROGRESS_ROWS,
    };
    steps.read(
        progress::PROGRESS_READ.into(),
        trino::campaign_progress_read(&run)?,
        expects,
    );
    Ok(job.bundle(steps))
}

/// A deleted campaign's rows of the job's dataset removed from gold, every
/// cut's (the campaign is gone from PostgreSQL already): counted, then
/// deleted. Nothing read back.
pub fn forget_campaign(job: &Job<'_>, campaign: &str) -> Result<Bundle, CompileError> {
    let dataset = job.dataset()?;
    let mut steps = Steps::default();
    steps.count_then_delete(
        "forget_campaign",
        trino::campaign_rows(dataset, campaign)?,
        trino::delete_campaign(dataset, campaign)?,
    );
    Ok(job.bundle(steps))
}

#[cfg(test)]
mod tests {
    use super::*;
    use quality::bundle::RunAs;

    fn mapping() -> Mapping {
        Mapping::parse(
            "dataset: clients\nsource: clients\nkey: [Doc]\nfields:\n  \
             Doc: { column: doc, type: text }\n  \
             Advisor: { column: advisor, type: text, roles: [dimension, advisor] }\n",
        )
        .unwrap()
    }

    fn scope() -> CampaignScope {
        CampaignScope {
            id: "6f1c1b0e-6a7e-4d1e-9a1a-0c0b5b0f2a11".into(),
            name: "Prueba".into(),
            goal: "close_percent".into(),
            target: 50.0,
            starts_on: "2026-12-07".into(),
            rules: vec!["r1".into()],
            advisors: Some(vec!["5001".into()]),
        }
    }

    fn job() -> Job<'static> {
        Job {
            run: "job-9",
            kind: "campaign_progress",
            dataset: Some("clients"),
            cut: Some("2026-12-07"),
            attempt: 1,
            run_seq: Some(42),
            catalog_commit: None,
        }
    }

    #[test]
    fn it_rewrites_the_evaluated_run_s_rows_and_reads_them_back() {
        let m = mapping();
        let campaigns = [scope()];
        let input = CampaignProgressInput {
            mapping: &m,
            evaluated: "eval-3",
            campaigns: &campaigns,
        };
        let b = campaign_progress(&job(), &input).unwrap();
        assert!(b.well_formed());
        let ids: Vec<&str> = b.statements.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "run_campaign_progress_rows",
                "run_campaign_progress",
                "campaign_progress_0",
                progress::PROGRESS_READ
            ]
        );
        for s in &b.statements[..3] {
            assert!(s.sql.contains("'eval-3'"), "{}", s.sql);
            assert!(!s.sql.contains("silver"), "no lake read: {}", s.sql);
        }
        let read = b.statements.last().unwrap();
        assert_eq!(read.run_as, RunAs::Report);
        assert!(read.sql.contains("run_id = 'eval-3'"), "{}", read.sql);
    }

    #[test]
    fn a_deleted_campaign_s_rows_are_counted_then_deleted_with_gold_s_lock() {
        let mut j = job();
        j.cut = None;
        let b = forget_campaign(&j, "6f1c1b0e-6a7e-4d1e-9a1a-0c0b5b0f2a11").unwrap();
        assert!(b.well_formed());
        let ids: Vec<&str> = b.statements.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["forget_campaign_rows", "forget_campaign"]);
        let delete = &b.statements[1];
        assert!(delete.sql.starts_with("DELETE FROM"), "{}", delete.sql);
        assert!(delete
            .sql
            .contains("campaign = '6f1c1b0e-6a7e-4d1e-9a1a-0c0b5b0f2a11'"));
        assert!(delete.sql.contains("dataset = 'clients'"));
        assert!(delete.lock.is_some(), "gold's mutex");
        assert!(forget_campaign(&j, "x' OR '1'='1")
            .is_ok_and(|b| b.statements[1].sql.contains("'x'' OR ''1''=''1'")));
    }

    #[test]
    fn it_needs_a_cut_and_a_run_seq() {
        let m = mapping();
        let input = CampaignProgressInput {
            mapping: &m,
            evaluated: "eval-3",
            campaigns: &[],
        };
        let mut j = job();
        j.cut = None;
        assert_eq!(
            campaign_progress(&j, &input).unwrap_err(),
            CompileError::Incomplete("cut")
        );
        let mut j = job();
        j.run_seq = None;
        assert_eq!(
            campaign_progress(&j, &input).unwrap_err(),
            CompileError::Incomplete("run_seq")
        );
    }
}

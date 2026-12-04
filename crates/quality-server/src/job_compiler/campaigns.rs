//! The campaigns an evaluate writes progress for (decision 0098, point
//! 8): the approved ones running today (in each one's timezone) over the
//! dataset, each with its rules among the dataset's compiled rules (all but
//! those marked `campaign: false`, of its dimensions, decision 0105) and its advisors (every one, an office's codes
//! from the directory, or its list). A campaign only selects: the rules
//! and the evaluation are the same with or without it.

use chrono::{DateTime, Duration, Utc};
use quality::campaigns::store::approved_since;
use quality::campaigns::AdvisorScope;
use quality_rules::check::Compiled;
use quality_rules_trino::CampaignScope;
use quality_store::PgPool;

pub(super) async fn scopes(
    pool: &PgPool,
    dataset: &str,
    rules: &[Compiled],
    now: DateTime<Utc>,
) -> Result<Vec<CampaignScope>, String> {
    let since = (now - Duration::days(2)).date_naive();
    let mut offices = None;
    let mut out = Vec::new();
    for s in approved_since(pool, since)
        .await
        .map_err(|e| e.to_string())?
    {
        let c = &s.campaign;
        let today = c.schedule.today(now);
        if today < c.starts_on || today > c.ends_on || !c.datasets.iter().any(|d| d == dataset) {
            continue;
        }
        let advisors = match &c.advisors {
            AdvisorScope::All => None,
            AdvisorScope::List { advisors } => Some(advisors.clone()),
            AdvisorScope::Office { office } => {
                if offices.is_none() {
                    offices = Some(
                        quality::advisor_links::codes_of_offices(pool)
                            .await
                            .map_err(|e| e.to_string())?,
                    );
                }
                let codes = offices.as_ref().and_then(|o| o.get(office));
                Some(codes.cloned().unwrap_or_default())
            }
        };
        out.push(CampaignScope {
            id: s.id.to_string(),
            name: c.name.clone(),
            goal: c.goal.kind().into(),
            target: c.goal.target(),
            starts_on: c.starts_on.to_string(),
            rules: rules
                .iter()
                .filter(|r| c.follows(r.campaign.followed(), r.dimension.name()))
                .map(|r| r.id.clone())
                .collect(),
            advisors,
        });
    }
    Ok(out)
}

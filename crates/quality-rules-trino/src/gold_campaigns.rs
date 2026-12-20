//! `chart_campaign_progress` (decision 0098, point 8): per campaign
//! running over a client dataset, per owner and cut, the owner's
//! clients and mean ICD (the score, weighed by clients across datasets),
//! the campaign's findings open at its start (at the newest evaluated cut
//! on or before it, else its first), how many of those are closed now,
//! and its findings open and overdue now. Written by evaluate after the
//! owners' score; a campaign only selects: it changes no rule and no
//! evaluation. Aggregates only.

use quality::mapping::Mapping;
use quality_rules_sql::quote_text;

use crate::findings::Findings;
use crate::gold::GOLD;
use crate::gold_charts::this_run;
use crate::gold_owners::{owner_field, slas, DEFAULT_SLA_DAYS};
use crate::gold_write::Run;
use crate::{Error, Statement};

/// A campaign as one dataset's evaluate sees it: its rules among the
/// dataset's, and its owners (`None`: every one).
#[derive(Debug, Clone, PartialEq)]
pub struct CampaignScope {
    pub id: String,
    pub name: String,
    /// `close_percent` or `score_at_least`.
    pub goal: String,
    pub target: f64,
    /// Its first day, `YYYY-MM-DD`.
    pub starts_on: String,
    pub rules: Vec<String>,
    pub owners: Option<Vec<String>>,
}

/// The columns' list `IN (…)`, or `false` when empty.
fn among(column: &str, values: &[String]) -> Result<String, Error> {
    if values.is_empty() {
        return Ok("false".into());
    }
    let quoted = values
        .iter()
        .map(|v| quote_text(v))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(format!("{column} IN ({})", quoted.join(", ")))
}

/// The rows of campaign `c` at this run, if the dataset has an owner
/// field and the campaign targets some owner.
pub fn campaign_progress(
    run: &Run<'_>,
    mapping: &Mapping,
    c: &CampaignScope,
    current: Findings<'_>,
) -> Result<Option<Statement>, Error> {
    let Some((owner, _)) = owner_field(mapping) else {
        return Ok(None);
    };
    if c.owners.as_ref().is_some_and(Vec::is_empty) || !c.target.is_finite() {
        return Ok(None);
    }
    let dataset = quote_text(run.dataset)?;
    let dimension = quote_text(owner)?;
    let cut = run.cut.literal();
    let start = quote_text(&c.starts_on)?;
    let followed = |alias: &str| among(&format!("{alias}.rule"), &c.rules);
    let targeted = match &c.owners {
        Some(list) => among("a.owner", list)?,
        None => "true".into(),
    };
    let slas = slas(run, owner)?;
    Ok(Some(Statement {
        sql: format!(
            "WITH k AS (SELECT cut, run_id FROM (SELECT cut, max_by(run_id, run_seq) AS run_id, \
             max_by(records, run_seq) AS records FROM {GOLD}.\"run_summary\" \
             WHERE dataset = {dataset} AND cut < {cut} GROUP BY cut) WHERE records IS NOT NULL \
             UNION ALL SELECT {cut}, {run_id}), \
             b AS (SELECT cut, run_id FROM k WHERE cut = COALESCE((SELECT max(cut) FROM k \
             WHERE cut <= DATE {start}), (SELECT min(cut) FROM k))), \
             st AS (SELECT COALESCE(g.grp, '') AS owner, f.record, f.rule \
             FROM {GOLD}.\"findings\" f JOIN b ON f.cut = b.cut AND f.run_id = b.run_id \
             JOIN {GOLD}.\"finding_groups\" g ON g.dataset = f.dataset AND g.cut = f.cut \
             AND g.run_id = f.run_id AND g.record = f.record AND g.dimension = {dimension} \
             WHERE f.dataset = {dataset} AND {st_rules}), \
             nw AS (SELECT COALESCE(fg.grp, '') AS owner, f.record, f.rule, f.since \
             FROM {now} f JOIN {groups} fg ON fg.record = f.record AND fg.dimension = {dimension} \
             WHERE {nw_rules}), \
             o AS (SELECT owner, count(*) AS n FROM st GROUP BY 1), \
             c AS (SELECT st.owner, count(*) AS closed FROM st LEFT JOIN nw \
             ON nw.record = st.record AND nw.rule = st.rule WHERE nw.record IS NULL GROUP BY 1), \
             n AS (SELECT nw.owner, count(*) AS open, count(*) FILTER (WHERE \
             date_diff('day', nw.since, {cut}) > COALESCE(sg.days, sd.days, {DEFAULT_SLA_DAYS})) \
             AS overdue FROM nw LEFT JOIN {slas} sg ON sg.grp = nw.owner \
             LEFT JOIN {slas} sd ON sd.grp IS NULL GROUP BY 1), \
             s AS (SELECT owner, clients, icd FROM {GOLD}.\"chart_owner_score\" WHERE {this}), \
             a AS (SELECT owner FROM s UNION SELECT owner FROM o UNION SELECT owner FROM n) \
             SELECT {id}, {name}, a.owner, {goal}, DOUBLE '{target}', (SELECT cut FROM b), \
             COALESCE(s.clients, 0), s.icd, COALESCE(o.n, 0), COALESCE(c.closed, 0), \
             COALESCE(n.open, 0), COALESCE(n.overdue, 0) \
             FROM a LEFT JOIN s ON s.owner = a.owner LEFT JOIN o ON o.owner = a.owner \
             LEFT JOIN c ON c.owner = a.owner LEFT JOIN n ON n.owner = a.owner \
             WHERE {targeted}",
            run_id = quote_text(run.run_id)?,
            st_rules = followed("f")?,
            nw_rules = followed("f")?,
            now = current.findings,
            groups = current.groups,
            this = this_run(run)?,
            id = quote_text(&c.id)?,
            name = quote_text(&c.name)?,
            goal = quote_text(&c.goal)?,
            target = c.target,
        ),
    }))
}

/// The campaigns' rows of this run, read back for the core (as the
/// report user, which reads gold): campaign, owner and the numbers.
pub fn campaign_progress_read(run: &Run<'_>) -> Result<Statement, Error> {
    Ok(Statement {
        sql: format!(
            "SELECT campaign, owner, clients, icd, open_at_start, closed, open, overdue \
             FROM {GOLD}.\"chart_campaign_progress\" WHERE {} ORDER BY campaign, owner",
            this_run(run)?
        ),
    })
}

/// A deleted campaign's rows of `dataset`, every cut's: counted, then
/// deleted (only once counted).
fn of_campaign(dataset: &str, campaign: &str) -> Result<String, Error> {
    Ok(format!(
        "{GOLD}.\"chart_campaign_progress\" WHERE dataset = {} AND campaign = {}",
        quote_text(dataset)?,
        quote_text(campaign)?
    ))
}

/// How many rows a deleted campaign left in `dataset`'s chart.
pub fn campaign_rows(dataset: &str, campaign: &str) -> Result<Statement, Error> {
    Ok(Statement {
        sql: format!("SELECT count(*) FROM {}", of_campaign(dataset, campaign)?),
    })
}

/// Those rows deleted.
pub fn delete_campaign(dataset: &str, campaign: &str) -> Result<Statement, Error> {
    Ok(Statement {
        sql: format!("DELETE FROM {}", of_campaign(dataset, campaign)?),
    })
}

#[cfg(test)]
#[path = "gold_campaigns_tests.rs"]
mod tests;

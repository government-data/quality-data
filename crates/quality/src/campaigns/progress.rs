//! Each advisor's numbers in a campaign (decision 0098, point 8), from an
//! evaluate's read-back of its `chart_campaign_progress` rows (as the
//! report user, like the index's rows: aggregates only) into
//! `quality.campaign_progress`, the dataset's latest cut per campaign.
//! The e-mails read them from there.

use chrono::NaiveDate;
use serde_json::Value;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

/// The job that writes them at a cut already evaluated: for a campaign
/// approved or started after the day's cuts.
pub const JOB_KIND: &str = "campaign_progress";

/// The campaign a `campaign_progress` job `run` removes from gold, when
/// it is one for a deleted campaign (`{"forget": <id>}`).
pub async fn forgotten(pool: &sqlx::PgPool, run: &str) -> Result<Option<String>, sqlx::Error> {
    let Ok(id) = Uuid::parse_str(run) else {
        return Ok(None);
    };
    sqlx::query_scalar("SELECT parameters->>'forget' FROM quality.jobs WHERE id = $1 AND kind = $2")
        .bind(id)
        .bind(JOB_KIND)
        .fetch_optional(pool)
        .await
        .map(Option::flatten)
}

/// The evaluate's statement that reads them back.
pub const PROGRESS_READ: &str = "campaign_progress";

/// Its columns, as `(name, Trino type)`.
pub const PROGRESS_COLUMNS: [(&str, &str); 8] = [
    ("campaign", "varchar"),
    ("advisor", "varchar"),
    ("clients", "bigint"),
    ("icd", "double"),
    ("open_at_start", "bigint"),
    ("closed", "bigint"),
    ("open", "bigint"),
    ("overdue", "bigint"),
];

/// The most rows one evaluate reads back: campaigns × advisors.
pub const MAX_PROGRESS_ROWS: u64 = 100_000;

/// One row: campaign, advisor, then six numbers (the ICD may be absent).
type Row = (Uuid, String, i64, Option<f64>, i64, i64, i64, i64);

fn row(v: &[Value]) -> Option<Row> {
    let [campaign, advisor, clients, icd, start, closed, open, overdue] = v else {
        return None;
    };
    let n = |v: &Value| v.as_i64().unwrap_or(0).max(0);
    Some((
        Uuid::parse_str(campaign.as_str()?).ok()?,
        advisor.as_str()?.to_string(),
        n(clients),
        icd.as_f64(),
        n(start),
        n(closed),
        n(open),
        n(overdue),
    ))
}

/// `dataset`'s cut `cut` (run `run`): for each campaign in `rows`, its
/// rows replace that dataset's at this cut or an older one; a newer cut's
/// stay. A row of an unknown campaign or that does not parse is left out.
pub async fn take(
    tx: &mut Transaction<'_, Postgres>,
    dataset: &str,
    cut: NaiveDate,
    run: &str,
    rows: &[Vec<Value>],
) -> Result<usize, sqlx::Error> {
    let parsed: Vec<Row> = rows.iter().filter_map(|r| row(r)).collect();
    let mut campaigns: Vec<Uuid> = parsed.iter().map(|r| r.0).collect();
    campaigns.sort();
    campaigns.dedup();
    for c in &campaigns {
        sqlx::query(
            "DELETE FROM quality.campaign_progress WHERE campaign = $1 AND dataset = $2 \
             AND cut <= $3",
        )
        .bind(c)
        .bind(dataset)
        .bind(cut)
        .execute(&mut **tx)
        .await?;
    }
    let mut kept = 0;
    for (campaign, advisor, clients, icd, start, closed, open, overdue) in &parsed {
        kept += sqlx::query(
            "INSERT INTO quality.campaign_progress (campaign, dataset, advisor, cut, run, \
             clients, icd, open_at_start, closed, open, overdue) \
             SELECT $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11 \
             WHERE EXISTS (SELECT 1 FROM quality.campaigns WHERE id = $1) \
             ON CONFLICT (campaign, dataset, advisor) DO NOTHING",
        )
        .bind(campaign)
        .bind(dataset)
        .bind(advisor)
        .bind(cut)
        .bind(run)
        .bind(clients)
        .bind(icd)
        .bind(start)
        .bind(closed)
        .bind(open)
        .bind(overdue)
        .execute(&mut **tx)
        .await?
        .rows_affected();
    }
    Ok(usize::try_from(kept).unwrap_or(usize::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_row_is_a_campaign_an_advisor_and_its_numbers() {
        let ok = [
            json!("6f1c1b0e-6a7e-4d1e-9a1a-0c0b5b0f2a11"),
            json!("5001"),
            json!(10),
            json!(0.9),
            json!(8),
            json!(2),
            json!(6),
            json!(1),
        ];
        let r = row(&ok).unwrap();
        assert_eq!((r.1.as_str(), r.2, r.3, r.5), ("5001", 10, Some(0.9), 2));
        let mut no_icd = ok.clone();
        no_icd[3] = Value::Null;
        assert_eq!(row(&no_icd).unwrap().3, None);
        let mut bad = ok.clone();
        bad[0] = json!("not-a-campaign");
        assert!(row(&bad).is_none());
        assert!(row(&ok[..7]).is_none());
    }
}

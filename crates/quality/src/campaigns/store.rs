//! The campaigns in PostgreSQL (`quality.campaigns`): drafts made and
//! changed, approved once, and only a draft deleted. An approved campaign
//! is never changed: what it selected is what it notified about. It may be
//! withdrawn: it notifies no more and keeps what it did.

use chrono::{DateTime, NaiveDate, Utc};
use serde_json::Value;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::Campaign;

/// A campaign as stored.
#[derive(Debug, Clone, PartialEq)]
pub struct Stored {
    pub id: Uuid,
    pub campaign: Campaign,
    /// `draft`, `approved` or `withdrawn`.
    pub state: State,
    pub created_by: String,
    pub created_at: DateTime<Utc>,
    pub updated_by: String,
    pub updated_at: DateTime<Utc>,
    pub approved_by: Option<String>,
    pub approved_at: Option<DateTime<Utc>>,
    pub withdrawn_by: Option<String>,
    pub withdrawn_at: Option<DateTime<Utc>>,
    pub withdrawn_reason: Option<String>,
}

/// Where a campaign is: a draft, approved (it notifies while it runs), or
/// withdrawn after its approval (it notifies no more).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Draft,
    Approved,
    Withdrawn,
}

impl State {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Approved => "approved",
            Self::Withdrawn => "withdrawn",
        }
    }

    fn parse(s: &str) -> Result<Self, sqlx::Error> {
        Ok(match s {
            "draft" => Self::Draft,
            "approved" => Self::Approved,
            "withdrawn" => Self::Withdrawn,
            other => {
                return Err(sqlx::Error::Decode(
                    format!("campaign state {other}").into(),
                ))
            }
        })
    }
}

/// Why a change was refused.
#[derive(Debug)]
pub enum StoreError {
    NotFound,
    /// It is approved: it no longer changes.
    NotDraft,
    /// Withdrawing it: it is not approved (a draft, or withdrawn already).
    NotApproved,
    /// Deleting an approved campaign: it is withdrawn first.
    NotWithdrawn,
    /// Another campaign has that name (in any case).
    NameTaken,
    Database(sqlx::Error),
}

impl From<sqlx::Error> for StoreError {
    fn from(e: sqlx::Error) -> Self {
        match &e {
            sqlx::Error::Database(d) if d.constraint() == Some("campaigns_name") => Self::NameTaken,
            _ => Self::Database(e),
        }
    }
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound => f.write_str("no such campaign"),
            Self::NotDraft => f.write_str("the campaign is approved"),
            Self::NotApproved => f.write_str("the campaign is not approved"),
            Self::NotWithdrawn => f.write_str("the campaign is not withdrawn"),
            Self::NameTaken => f.write_str("another campaign has that name"),
            Self::Database(e) => write!(f, "database: {e}"),
        }
    }
}

/// `owners`, or, on a row an earlier version wrote, its `advisors` in the
/// new shape (decision 0112's expand: both columns until the contract).
const COLUMNS: &str = "id, name, name_en, datasets, rules, \
     COALESCE(owners, CASE advisors->>'kind' \
       WHEN 'office' THEN jsonb_build_object('kind', 'group', 'group', advisors->'office') \
       WHEN 'list' THEN jsonb_build_object('kind', 'list', 'codes', advisors->'advisors') \
       ELSE advisors END) AS owners, starts_on, ends_on, goal, \
     schedule, state, created_by, created_at, updated_by, updated_at, approved_by, approved_at, \
     withdrawn_by, withdrawn_at, withdrawn_reason";

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    name: String,
    name_en: Option<String>,
    datasets: Vec<String>,
    rules: Value,
    owners: Value,
    starts_on: NaiveDate,
    ends_on: NaiveDate,
    goal: Value,
    schedule: Value,
    state: String,
    created_by: String,
    created_at: DateTime<Utc>,
    updated_by: String,
    updated_at: DateTime<Utc>,
    approved_by: Option<String>,
    approved_at: Option<DateTime<Utc>>,
    withdrawn_by: Option<String>,
    withdrawn_at: Option<DateTime<Utc>>,
    withdrawn_reason: Option<String>,
}

fn json<T: serde::de::DeserializeOwned>(v: Value) -> Result<T, sqlx::Error> {
    serde_json::from_value(v).map_err(|e| sqlx::Error::Decode(e.into()))
}

fn decode(r: Row) -> Result<Stored, sqlx::Error> {
    Ok(Stored {
        id: r.id,
        campaign: Campaign {
            name: r.name,
            name_en: r.name_en,
            datasets: r.datasets,
            rules: json(r.rules)?,
            owners: json(r.owners)?,
            starts_on: r.starts_on,
            ends_on: r.ends_on,
            goal: json(r.goal)?,
            schedule: json(r.schedule)?,
        },
        state: State::parse(&r.state)?,
        created_by: r.created_by,
        created_at: r.created_at,
        updated_by: r.updated_by,
        updated_at: r.updated_at,
        approved_by: r.approved_by,
        approved_at: r.approved_at,
        withdrawn_by: r.withdrawn_by,
        withdrawn_at: r.withdrawn_at,
        withdrawn_reason: r.withdrawn_reason,
    })
}

fn to_json<T: serde::Serialize>(v: &T) -> Value {
    serde_json::to_value(v).unwrap_or(Value::Null)
}

/// Every campaign, the newest first.
pub async fn list(pool: &PgPool) -> Result<Vec<Stored>, sqlx::Error> {
    let rows: Vec<Row> = sqlx::query_as(&format!(
        "SELECT {COLUMNS} FROM quality.campaigns ORDER BY starts_on DESC, lower(name)"
    ))
    .fetch_all(pool)
    .await?;
    rows.into_iter().map(decode).collect()
}

/// One campaign.
pub async fn get(pool: &PgPool, id: Uuid) -> Result<Option<Stored>, sqlx::Error> {
    let row: Option<Row> = sqlx::query_as(&format!(
        "SELECT {COLUMNS} FROM quality.campaigns WHERE id = $1"
    ))
    .bind(id)
    .fetch_optional(pool)
    .await?;
    row.map(decode).transpose()
}

/// The approved campaigns running on `day` (from their start to their
/// end, both included).
pub async fn running(pool: &PgPool, day: NaiveDate) -> Result<Vec<Stored>, sqlx::Error> {
    let rows: Vec<Row> = sqlx::query_as(&format!(
        "SELECT {COLUMNS} FROM quality.campaigns WHERE state = 'approved' \
         AND starts_on <= $1 AND ends_on >= $1 ORDER BY id"
    ))
    .bind(day)
    .fetch_all(pool)
    .await?;
    rows.into_iter().map(decode).collect()
}

/// The approved campaigns that end on `since` or later.
pub async fn approved_since(pool: &PgPool, since: NaiveDate) -> Result<Vec<Stored>, sqlx::Error> {
    let rows: Vec<Row> = sqlx::query_as(&format!(
        "SELECT {COLUMNS} FROM quality.campaigns WHERE state = 'approved' AND ends_on >= $1 \
         ORDER BY id"
    ))
    .bind(since)
    .fetch_all(pool)
    .await?;
    rows.into_iter().map(decode).collect()
}

/// A new draft by `by` in `tx`; its id.
pub async fn create(
    tx: &mut Transaction<'_, Postgres>,
    c: &Campaign,
    by: &str,
) -> Result<Uuid, StoreError> {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO quality.campaigns (id, name, datasets, rules, owners, advisors, starts_on, \
         ends_on, goal, schedule, created_by, updated_by, name_en) \
         VALUES ($1, $2, $3, $4, $5, $12, $6, $7, $8, $9, $10, $10, $11)",
    )
    .bind(id)
    .bind(&c.name)
    .bind(&c.datasets)
    .bind(to_json(&c.rules))
    .bind(to_json(&c.owners))
    .bind(c.starts_on)
    .bind(c.ends_on)
    .bind(to_json(&c.goal))
    .bind(to_json(&c.schedule))
    .bind(by)
    .bind(&c.name_en)
    .bind(c.owners.old_shape())
    .execute(&mut **tx)
    .await?;
    Ok(id)
}

/// A draft's state, locked for the rest of `tx`: refused unless a draft.
async fn draft(tx: &mut Transaction<'_, Postgres>, id: Uuid) -> Result<(), StoreError> {
    let state: Option<String> =
        sqlx::query_scalar("SELECT state FROM quality.campaigns WHERE id = $1 FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut **tx)
            .await?;
    match state.as_deref() {
        None => Err(StoreError::NotFound),
        Some("draft") => Ok(()),
        Some(_) => Err(StoreError::NotDraft),
    }
}

/// A draft replaced by `c`, by `by`.
pub async fn update(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
    c: &Campaign,
    by: &str,
) -> Result<(), StoreError> {
    draft(tx, id).await?;
    sqlx::query(
        "UPDATE quality.campaigns SET name = $2, datasets = $3, rules = $4, owners = $5, \
         advisors = $12, starts_on = $6, ends_on = $7, goal = $8, schedule = $9, updated_by = $10, \
         name_en = $11, updated_at = now() WHERE id = $1",
    )
    .bind(id)
    .bind(&c.name)
    .bind(&c.datasets)
    .bind(to_json(&c.rules))
    .bind(to_json(&c.owners))
    .bind(c.starts_on)
    .bind(c.ends_on)
    .bind(to_json(&c.goal))
    .bind(to_json(&c.schedule))
    .bind(by)
    .bind(&c.name_en)
    .bind(c.owners.old_shape())
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// A draft deleted.
pub async fn delete(tx: &mut Transaction<'_, Postgres>, id: Uuid) -> Result<(), StoreError> {
    draft(tx, id).await?;
    sqlx::query("DELETE FROM quality.campaigns WHERE id = $1")
        .bind(id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// A withdrawn campaign deleted with all it kept (its sends, deliveries,
/// invitations and numbers go with it; the accounts it invited stay), and
/// a `campaign_progress` job per dataset that removes its numbers from
/// gold: refused unless withdrawn (an approved one is withdrawn first, so
/// nothing is sent while it goes).
pub async fn delete_withdrawn(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
    datasets: &[String],
) -> Result<(), StoreError> {
    let state: Option<String> =
        sqlx::query_scalar("SELECT state FROM quality.campaigns WHERE id = $1 FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut **tx)
            .await?;
    match state.as_deref() {
        None => return Err(StoreError::NotFound),
        Some("withdrawn") => {}
        Some(_) => return Err(StoreError::NotWithdrawn),
    }
    sqlx::query("DELETE FROM quality.campaigns WHERE id = $1")
        .bind(id)
        .execute(&mut **tx)
        .await?;
    for dataset in datasets {
        crate::firing::queue_job(
            tx,
            super::progress::JOB_KIND,
            Some(dataset),
            &serde_json::json!({ "forget": id.to_string() }),
        )
        .await?;
    }
    Ok(())
}

/// A draft approved by `by`, now.
pub async fn approve(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
    by: &str,
) -> Result<(), StoreError> {
    draft(tx, id).await?;
    sqlx::query(
        "UPDATE quality.campaigns SET state = 'approved', approved_by = $2, approved_at = now() \
         WHERE id = $1",
    )
    .bind(id)
    .bind(by)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// An approved campaign withdrawn by `by`, now, for `reason`: refused
/// unless approved. Its e-mails still queued are not sent (`not_notified`,
/// `withdrawn`); how many.
pub async fn withdraw(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
    by: &str,
    reason: &str,
) -> Result<u64, StoreError> {
    let state: Option<String> =
        sqlx::query_scalar("SELECT state FROM quality.campaigns WHERE id = $1 FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut **tx)
            .await?;
    match state.as_deref() {
        None => return Err(StoreError::NotFound),
        Some("approved") => {}
        Some(_) => return Err(StoreError::NotApproved),
    }
    sqlx::query(
        "UPDATE quality.campaigns SET state = 'withdrawn', withdrawn_by = $2, \
         withdrawn_at = now(), withdrawn_reason = $3 WHERE id = $1",
    )
    .bind(id)
    .bind(by)
    .bind(reason)
    .execute(&mut **tx)
    .await?;
    let dropped = sqlx::query(
        "UPDATE quality.campaign_deliveries SET state = 'not_notified', reason = 'withdrawn', \
         updated_at = now() WHERE campaign = $1 AND state = 'queued'",
    )
    .bind(id)
    .execute(&mut **tx)
    .await?
    .rows_affected();
    Ok(dropped)
}

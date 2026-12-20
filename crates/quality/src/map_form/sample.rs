//! A map job's sample, kept until the form is published (decision 0111,
//! migration 0010): the job ends `done`, its table's profile waits here.
//! "Sampled" is a sample not yet published.

use sqlx::PgPool;
use uuid::Uuid;

use crate::proposal::TableProfile;

/// A kept sample.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sampled {
    pub dataset: String,
    pub profile: TableProfile,
    pub published: bool,
    /// Who queued the map (an account id), from the job.
    pub requested_by: Option<String>,
    /// The installation's patterns the job measured with.
    pub parameters: serde_json::Value,
}

/// Keeps the profile of the map `job` (again: replaced, not yet published).
pub async fn keep(
    pool: &PgPool,
    job: Uuid,
    dataset: &str,
    profile: &TableProfile,
) -> Result<(), sqlx::Error> {
    let profile =
        serde_json::to_value(profile).map_err(|e| sqlx::Error::Protocol(e.to_string()))?;
    sqlx::query(
        "INSERT INTO quality.map_samples (job, dataset, profile) VALUES ($1, $2, $3)
         ON CONFLICT (job) DO UPDATE SET profile = EXCLUDED.profile
          WHERE quality.map_samples.published_at IS NULL",
    )
    .bind(job)
    .bind(dataset)
    .bind(profile)
    .execute(pool)
    .await
    .map(|_| ())
}

/// The sample of the map `job`, if it was kept.
pub async fn of(pool: &PgPool, job: Uuid) -> Result<Option<Sampled>, sqlx::Error> {
    let row: Option<(String, serde_json::Value, bool, serde_json::Value)> = sqlx::query_as(
        "SELECT s.dataset, s.profile, s.published_at IS NOT NULL, j.parameters
           FROM quality.map_samples s JOIN quality.jobs j ON j.id = s.job
          WHERE s.job = $1",
    )
    .bind(job)
    .fetch_optional(pool)
    .await?;
    let Some((dataset, profile, published, parameters)) = row else {
        return Ok(None);
    };
    let profile = serde_json::from_value(profile).map_err(|e| sqlx::Error::Decode(Box::new(e)))?;
    Ok(Some(Sampled {
        dataset,
        profile,
        published,
        requested_by: parameters
            .get("requested_by")
            .and_then(|v| v.as_str())
            .map(str::to_owned),
        parameters,
    }))
}

/// Marks the sample of `job` published; `false` when it already was.
pub async fn published(pool: &PgPool, job: Uuid) -> Result<bool, sqlx::Error> {
    let done = sqlx::query(
        "UPDATE quality.map_samples SET published_at = now()
          WHERE job = $1 AND published_at IS NULL",
    )
    .bind(job)
    .execute(pool)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Gives back the claim of [`published`] after a publish that failed.
pub async fn unpublished(pool: &PgPool, job: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE quality.map_samples SET published_at = NULL WHERE job = $1")
        .bind(job)
        .execute(pool)
        .await
        .map(|_| ())
}

/// Whether the map `job`'s sample waits for the form: kept, not published.
pub async fn waiting(pool: &PgPool, job: Uuid) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM quality.map_samples WHERE job = $1 AND published_at IS NULL)",
    )
    .bind(job)
    .fetch_one(pool)
    .await
}

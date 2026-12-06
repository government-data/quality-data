//! A map job on the application's side (decisions 0038 and 0053): the
//! table's profile (counts, never a value) a Trino run read becomes a proposal
//! (`quality::proposal`) published on `main` of the catalog, and
//! today's cut of the new dataset is opened with its extraction. A repeated
//! report finds the dataset there and its cut opened.

use async_trait::async_trait;
use axum::http::StatusCode;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use uuid::Uuid;

use crate::firing::{open_cut, CutRequest};
use crate::proposal::{propose, Alerts, Patterns, TableProfile};
use crate::schedule::{self, Rerun};
use crate::schedule_store::platform_timezone;

/// What a map job reports: the table it profiled.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MapReport {
    pub profile: TableProfile,
}

/// Where proposals are published: `main` of the catalog.
#[async_trait]
pub trait Drafts: Send + Sync {
    /// Writes the dataset on `main` if it is not there; its commit, or
    /// `None` if it is: a dataset is never written over by a map.
    async fn publish(
        &self,
        dataset: &str,
        mapping: &str,
        rules: &[(String, String)],
    ) -> Result<Option<String>, String>;
}

/// Turns `profile` into `dataset`'s proposal, publishes it on `main` and
/// opens the dataset's first cut: a Trino run's profile (decision 0090,
/// ruling 79).
pub(crate) async fn publish(
    pool: &PgPool,
    (drafts, alerts): (Option<&dyn Drafts>, Option<&Alerts>),
    parameters: &serde_json::Value,
    dataset: &str,
    profile: &TableProfile,
) -> Result<(), StatusCode> {
    let asked = |key: &str| parameters.get(key).and_then(|v| v.as_str());
    let (Some(drafts), Some(alerts)) = (drafts, alerts) else {
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    };
    // The patterns the job profiled with: its proposal checks the same.
    let proposal = propose(dataset, profile, &Patterns::of_job(parameters), alerts);
    drafts
        .publish(dataset, &proposal.mapping, &proposal.rules)
        .await
        .map_err(|e| {
            tracing::error!("map publish: {e}");
            StatusCode::SERVICE_UNAVAILABLE
        })?;
    first_cut(pool, dataset, asked("requested_by"))
        .await
        .map_err(|e| {
            tracing::error!("map cut: {e}");
            StatusCode::SERVICE_UNAVAILABLE
        })
}

/// Today's cut of `dataset`, as _Run now_ opens it; one already there is
/// left as it is.
async fn first_cut(pool: &PgPool, dataset: &str, by: Option<&str>) -> Result<(), sqlx::Error> {
    let now = Utc::now();
    // Today in the platform's time zone, as _Run now_ and the schedules.
    let timezone = platform_timezone(pool).await?;
    let date =
        schedule::cut_date(now, &timezone).map_err(|e| sqlx::Error::Protocol(e.to_string()))?;
    let request = CutRequest {
        dataset,
        date,
        rerun: Rerun::Block,
        schedule: None,
        requested_by: by.and_then(|b| Uuid::parse_str(b).ok()),
        due_at: now,
    };
    let mut tx = pool.begin().await?;
    open_cut(&mut tx, &request).await?;
    tx.commit().await
}

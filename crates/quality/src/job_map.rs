//! A map on the application's side (decisions 0038, 0053 and 0111): what a
//! map job reports, where the form publishes a new dataset (`main` of the
//! catalog), and the new dataset's first cut, opened with its extraction
//! once published (`crate::map_form`).

use async_trait::async_trait;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use uuid::Uuid;

use crate::firing::{open_cut, CutRequest};
use crate::proposal::TableProfile;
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

/// Today's cut of `dataset`, as _Run now_ opens it; one already there is
/// left as it is.
pub(crate) async fn first_cut(
    pool: &PgPool,
    dataset: &str,
    by: Option<&str>,
) -> Result<(), sqlx::Error> {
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

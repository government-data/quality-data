//! The job grants route (decision 0090, point 7.2; rulings 84 and 97):
//! `GET /internal/quality/v1/job-grants`, which the Trino rules merge asks
//! with a machine token of the core's provider (audience `core`), filled
//! from the catalog's `main`, with the people's grants (decision 0089),
//! which the core's IAM answers (`/v1/iam/grantees`), and each open console
//! run's. Beside it, `POST /internal/quality/v1/silver-reads` (decision
//! 0089's amendment): the same caller reports each person's read of silver
//! through Trino, recorded in the core's audit chain
//! (`/v1/audit/silver-reads`). Decision 0107.

use std::sync::Arc;

use axum::Router;
use chrono::{DateTime, Utc};
use contracts::{Grantee, Grantees};
use quality::catalog::Catalog;
use quality::silver_reads_api::{SilverRead, SilverReadLog};
use quality_store::PgPool;
use reqwest::Method;
use serde_json::json;

use crate::core::Core;
use crate::runners::RunnerTokens;

/// Who may do an action on which resources, as the core's IAM answers.
struct CoreGrantees(Arc<Core>);

#[async_trait::async_trait]
impl Grantees for CoreGrantees {
    async fn allowed(&self, action: &str, resources: &[String]) -> Result<Vec<Grantee>, String> {
        let body = json!({ "action": action, "resources": resources });
        let (_, v) = self
            .0
            .call(Method::POST, "/v1/iam/grantees", Some(&body))
            .await
            .map_err(|e| e.to_string())?;
        let listed = v["grantees"].as_array().ok_or("the grantees' shape")?;
        Ok(listed
            .iter()
            .filter_map(|g| {
                Some(Grantee {
                    account: g["account"].as_str()?.to_string(),
                    resources: serde_json::from_value(g["resources"].clone()).ok()?,
                })
            })
            .collect())
    }
}

/// The reads of silver, in the core's audit chain.
struct CoreSilverReads(Arc<Core>);

#[async_trait::async_trait]
impl SilverReadLog for CoreSilverReads {
    async fn record(&self, read: &SilverRead) -> Result<bool, String> {
        let at: DateTime<Utc> = read.at.into();
        let body = json!({
            "account": read.account, "reporter": read.reporter, "dataset": read.dataset,
            "query_id": read.query_id, "statement_digest": read.statement_digest,
            "rows_shown": read.rows, "fields_shown": read.columns, "ip": read.ip,
            "user_agent": read.source, "occurred_at": at,
        });
        let (_, v) = self
            .0
            .call(Method::POST, "/v1/audit/silver-reads", Some(&body))
            .await
            .map_err(|e| e.to_string())?;
        Ok(v["recorded"].as_bool().unwrap_or(false))
    }
}

/// The routes: the reads of silver with the core; the grants also with the
/// catalog.
pub(crate) fn routes(core: &Arc<Core>, catalog: Option<Arc<dyn Catalog>>, pool: &PgPool) -> Router {
    let tokens = || Arc::new(RunnerTokens(core.clone()));
    let reads =
        quality::silver_reads_api::routes(tokens(), Arc::new(CoreSilverReads(core.clone())));
    let Some(catalog) = catalog else {
        return reads;
    };
    quality::job_grants_api::routes_with_consoles(
        catalog,
        tokens(),
        Some(Arc::new(CoreGrantees(core.clone()))),
        pool.clone(),
    )
    .merge(reads)
}

//! A run's Trino token (decision 0090, point 7.1): the job runner that
//! holds a run's pinned bundle asks the core, with its machine token, for
//! a token of one of the run's Trino users (`job_<user>_<dataset>`). The
//! core gives only the users the run's kind needs, records the token in
//! the audit log first (decision 0030, point 3) and never keeps or prints
//! it. A run with no pinned bundle gets none.

use std::fmt;
use std::sync::Arc;

use async_trait::async_trait;
use axum::extract::{Path, State};
use axum::http::{header::AUTHORIZATION, HeaderMap, StatusCode};
use axum::routing::post;
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::job_sources::{self, IssueLog};
use crate::machine_tokens::MachineTokens;

/// A job's Trino user kind, as Trino's user mapping names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrinoUser {
    /// Reads its dataset's layers and writes gold and the scratch rows.
    Rules,
    /// Reads gold and its tables' `$refs`.
    Report,
    /// Prepares and maintains its dataset's bronze and silver.
    Maint,
    /// Reads its sources and loads its dataset's bronze.
    Extract,
    /// Reads its dataset's silver and bronze only: a rule test's records
    /// (point 7.4, ruling 83).
    Sample,
    /// Reads the bronze, silver and gold of the datasets its asker may
    /// view, for one run only: a console statement (ruling 84).
    Console,
    /// Reads the findings key and gold's entities and current runs, for
    /// one run only: an entity's lookup (ruling 102).
    Lookup,
    /// Reads one source's catalog: its listing (a `tables` job), a page of
    /// a table's records (`records`) or a table's profile (`map`).
    Source,
    /// Drops and creates one source's Trino catalog: `job_catalog`, the
    /// owner of the sources' catalogs (a `catalog` job).
    Catalog,
    /// Reads its dataset's bronze and silver and writes the checked e-mail
    /// domains: a `domains` job (decision 0097).
    Domains,
    /// Reads its dataset's bronze and silver table for the owners'
    /// directory: a `directory` job (decision 0098, ruling 8).
    Directory,
    /// `qd-admin`, owner of everything: only for a run of a pinned
    /// `install` bundle, gold's install (ruling of 2026-12-01 on gap B).
    Admin,
}

impl TrinoUser {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Rules => "rules",
            Self::Report => "report",
            Self::Maint => "maint",
            Self::Extract => "extract",
            Self::Sample => "sample",
            Self::Console => "console",
            Self::Lookup => "lookup",
            Self::Source => "source",
            Self::Catalog => "catalog",
            Self::Domains => "domains",
            Self::Directory => "directory",
            Self::Admin => "admin",
        }
    }
}

/// The target `qd-admin`'s token is recorded over: no dataset, no source.
const ADMIN_TARGET: &str = "qd_admin";

/// The target of gold's maintenance user, `job_maint_gold`.
const GOLD_TARGET: &str = "gold";

/// The Trino users a run of `kind` needs: those of the kinds compiled for
/// Trino, each over its dataset.
fn users_of(kind: &str) -> &'static [TrinoUser] {
    match kind {
        "evaluate" | "backfill" | "rule_test" | "retract" | "slas" | "campaign_progress"
        | "dataset_dashboard" => &[TrinoUser::Rules, TrinoUser::Report],
        "prepare" | "maintain" => &[TrinoUser::Maint],
        "test_rule" => &[TrinoUser::Sample, TrinoUser::Report],
        "query" => &[TrinoUser::Console],
        "entity_key" => &[TrinoUser::Lookup],
        // A derive writes silver as the extract user (point 7.2) and pins
        // bronze as the report user.
        "extract" | "derive" => &[TrinoUser::Extract, TrinoUser::Report],
        // A source's fingerprint per day, read by the extract user
        // (decision 0109).
        crate::bundle::FINGERPRINT => &[TrinoUser::Extract],
        "tables" | "records" | "map" => &[TrinoUser::Source],
        "catalog" => &[TrinoUser::Catalog],
        crate::bundle::INSTALL => &[TrinoUser::Admin],
        // Its own user reads the cut's domains and writes their outcome;
        // the report user pins the cut's tables (decision 0097).
        crate::bundle::DOMAINS => &[TrinoUser::Domains, TrinoUser::Report],
        // Its own user reads the directory's pages; the report user pins
        // the cut's tables (decision 0098, ruling 8).
        crate::bundle::DIRECTORY => &[TrinoUser::Directory, TrinoUser::Report],
        _ => &[],
    }
}

/// A token as given: kept in the job runner's memory only.
#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct TrinoToken {
    pub access_token: String,
    pub expires_in: u64,
}

impl fmt::Debug for TrinoToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TrinoToken")
            .field("expires_in", &self.expires_in)
            .finish_non_exhaustive()
    }
}

/// The port to the provider: a token whose subject is
/// `job:<job>:<user>:<dataset>`, `act` the job runner's machine.
#[async_trait]
pub trait TrinoTokens: Send + Sync {
    async fn issue(
        &self,
        job: Uuid,
        user: TrinoUser,
        dataset: &str,
        actor: &str,
    ) -> Result<TrinoToken, String>;
}

/// What the route uses besides the database.
#[derive(Clone)]
pub struct RunTokenServices {
    /// Machine tokens for the core's audience, as the bundle route takes
    /// them (ruling 97).
    pub tokens: Arc<dyn MachineTokens>,
    pub issuer: Arc<dyn TrinoTokens>,
    pub log: Arc<dyn IssueLog>,
}

impl fmt::Debug for RunTokenServices {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RunTokenServices").finish_non_exhaustive()
    }
}

/// Which user the job runner asks a token for.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TokenAsk {
    pub user: TrinoUser,
}

#[derive(Clone)]
struct RunTokenApi {
    pool: PgPool,
    services: RunTokenServices,
}

/// `POST /internal/quality/v1/runs/{run}/trino-token`.
pub fn routes(pool: PgPool, services: RunTokenServices) -> Router {
    Router::new()
        .route(
            "/internal/quality/v1/runs/{run}/trino-token",
            post(token_of),
        )
        .with_state(RunTokenApi { pool, services })
}

type Refusal = (StatusCode, Json<Value>);

fn refused(status: StatusCode, error: &str) -> Refusal {
    (status, Json(json!({ "error": error })))
}

async fn token_of(
    State(api): State<RunTokenApi>,
    Path(run): Path<String>,
    headers: HeaderMap,
    Json(ask): Json<TokenAsk>,
) -> Result<Json<TrinoToken>, Refusal> {
    let caller = headers
        .get(AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.strip_prefix("Bearer "))
        .and_then(|t| api.services.tokens.client(t))
        .ok_or_else(|| refused(StatusCode::UNAUTHORIZED, "unauthorized"))?;
    let job = Uuid::parse_str(&run).map_err(|_| refused(StatusCode::BAD_REQUEST, "invalid_run"))?;
    let pinned: Option<(String, Option<String>, Option<String>)> =
        sqlx::query_as("SELECT kind, dataset, source FROM quality.job_bundles WHERE run = $1")
            .bind(&run)
            .fetch_optional(&api.pool)
            .await
            .map_err(|e| {
                tracing::error!("reading the run's bundle: {e}");
                refused(StatusCode::INTERNAL_SERVER_ERROR, "internal")
            })?;
    let (kind, dataset, source) =
        pinned.ok_or_else(|| refused(StatusCode::NOT_FOUND, "no_bundle"))?;
    // A source's user is over its source; every other over the dataset;
    // gold's maintenance (a `maintain` with no dataset) is `job_maint_gold`
    // (decision 0090, ruling 125).
    let target = match ask.user {
        TrinoUser::Source | TrinoUser::Catalog => source,
        TrinoUser::Admin => Some(ADMIN_TARGET.into()),
        TrinoUser::Console | TrinoUser::Lookup => Some(crate::console_run::console_target(job)),
        TrinoUser::Maint if kind == "maintain" => dataset.or_else(|| Some(GOLD_TARGET.into())),
        _ => dataset,
    };
    let dataset = target
        .filter(|_| users_of(&kind).contains(&ask.user))
        .ok_or_else(|| refused(StatusCode::FORBIDDEN, "user_not_allowed"))?;
    if matches!(ask.user, TrinoUser::Console | TrinoUser::Lookup) {
        crate::rules_freshness::wait_for_rules(&api.pool, job).await;
    } else if !matches!(
        ask.user,
        TrinoUser::Source | TrinoUser::Catalog | TrinoUser::Admin
    ) {
        crate::rules_freshness::wait_for_bucket(&api.pool, job, &dataset).await;
    }
    let actor = caller.worker_prefix();
    let resource = match ask.user {
        TrinoUser::Admin => "trino/qd-admin".to_string(),
        user => format!("trino/job_{}_{dataset}", user.as_str()),
    };
    job_sources::record(
        Some(api.services.log.as_ref()),
        job,
        &kind,
        &actor,
        &headers,
        &resource,
    )
    .await
    .map_err(|status| refused(status, "not_recorded"))?;
    let token = api
        .services
        .issuer
        .issue(job, ask.user, &dataset, &actor)
        .await
        .map_err(|e| {
            tracing::error!(run, "issuing a Trino token: {e}");
            refused(StatusCode::SERVICE_UNAVAILABLE, "not_issued")
        })?;
    tracing::info!(run, kind, user = ask.user.as_str(), "trino token given");
    Ok(Json(token))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_kinds_compiled_for_trino_get_users_and_a_token_never_prints() {
        assert_eq!(users_of("evaluate"), [TrinoUser::Rules, TrinoUser::Report]);
        assert_eq!(users_of("derive"), [TrinoUser::Extract, TrinoUser::Report]);
        assert!(users_of("reindex").is_empty());
        assert_eq!(users_of("domains"), [TrinoUser::Domains, TrinoUser::Report]);
        assert_eq!(
            users_of("directory"),
            [TrinoUser::Directory, TrinoUser::Report]
        );
        assert_eq!(users_of("extract"), [TrinoUser::Extract, TrinoUser::Report]);
        assert_eq!(users_of("prepare"), [TrinoUser::Maint]);
        assert_eq!(users_of("maintain"), [TrinoUser::Maint]);
        assert_eq!(users_of("catalog"), [TrinoUser::Catalog]);
        assert_eq!(users_of("install"), [TrinoUser::Admin]);
        assert!(!users_of("evaluate").contains(&TrinoUser::Admin));
        let ask: TokenAsk = serde_json::from_str(r#"{"user":"catalog"}"#).unwrap();
        assert_eq!(ask.user, TrinoUser::Catalog);
        let t = TrinoToken {
            access_token: "secret-token".into(),
            expires_in: 900,
        };
        assert!(!format!("{t:?}").contains("secret"));
        let ask: TokenAsk = serde_json::from_str(r#"{"user":"report"}"#).unwrap();
        assert_eq!(ask.user, TrinoUser::Report);
        assert!(serde_json::from_str::<TokenAsk>(r#"{"user":"job_rules_x"}"#).is_err());
    }
}

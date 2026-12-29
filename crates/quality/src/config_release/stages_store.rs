//! A staged release's stages and items on PostgreSQL
//! (`quality.config_stages`, `quality.config_release_items`, migration
//! 0039; core decision 0114).

use std::collections::BTreeMap;

use serde::Serialize;
use sqlx::Row;

use super::{Conflict, ReleaseStore, Submission};

/// A stage as the page lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Stage {
    pub n: i32,
    pub items: Vec<String>,
    /// `conflicts`, `loaded`, `abandoned`, `undone`.
    pub state: String,
    pub conflicts: Vec<Conflict>,
    pub upstream_before: Option<String>,
    pub main_commit: Option<String>,
    pub by: String,
    pub request_id: Option<String>,
    pub at: String,
    pub closed_by: Option<String>,
    pub closed_at: Option<String>,
}

/// An item's mark: `loaded` (by stage `stage`) or `set_aside`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Mark {
    pub state: String,
    pub stage: Option<i32>,
    pub by: String,
    pub at: String,
}

const AT: &str = "'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"'";

fn stage(r: &sqlx::postgres::PgRow) -> Result<Stage, sqlx::Error> {
    let conflicts: serde_json::Value = r.try_get("conflicts")?;
    Ok(Stage {
        n: r.try_get("n")?,
        items: r.try_get("items")?,
        state: r.try_get("state")?,
        conflicts: serde_json::from_value(conflicts).unwrap_or_default(),
        upstream_before: r.try_get("upstream_before")?,
        main_commit: r.try_get("main_commit")?,
        by: r.try_get("by_account")?,
        request_id: r.try_get("request_id")?,
        at: r.try_get("at")?,
        closed_by: r.try_get("closed_by")?,
        closed_at: r.try_get("closed_at")?,
    })
}

impl ReleaseStore {
    /// A release received to be staged: its body kept whole.
    pub async fn keep_contents(
        &self,
        version: &str,
        s: &serde_json::Value,
    ) -> Result<(), sqlx::Error> {
        sqlx::query("UPDATE quality.configuration_releases SET contents = $2 WHERE version = $1")
            .bind(version)
            .bind(s)
            .execute(self.pool())
            .await
            .map(|_| ())
    }

    /// A staged release's body, if it was kept.
    pub async fn contents(&self, version: &str) -> Result<Option<Submission>, sqlx::Error> {
        let v: Option<serde_json::Value> = sqlx::query_scalar(
            "SELECT contents FROM quality.configuration_releases WHERE version = $1",
        )
        .bind(version)
        .fetch_optional(self.pool())
        .await?
        .flatten();
        Ok(v.and_then(|v| serde_json::from_value(v).ok()))
    }

    /// Every stage of `version`, oldest first.
    pub async fn stages(&self, version: &str) -> Result<Vec<Stage>, sqlx::Error> {
        let sql = format!(
            "SELECT n, items, state, conflicts, upstream_before, main_commit, by_account,
                    request_id, to_char(at AT TIME ZONE 'UTC', {AT}) AS at, closed_by,
                    to_char(closed_at AT TIME ZONE 'UTC', {AT}) AS closed_at
               FROM quality.config_stages WHERE version = $1 ORDER BY n"
        );
        let rows = sqlx::query(&sql)
            .bind(version)
            .fetch_all(self.pool())
            .await?;
        rows.iter().map(stage).collect()
    }

    /// A new stage, its number.
    pub async fn open_stage(
        &self,
        version: &str,
        items: &[String],
        upstream_before: Option<&str>,
        by: &str,
        request_id: Option<&str>,
    ) -> Result<i32, sqlx::Error> {
        sqlx::query_scalar(
            "INSERT INTO quality.config_stages
                 (version, n, items, state, upstream_before, by_account, request_id)
             SELECT $1, COALESCE(max(n), 0) + 1, $2, 'conflicts', $3, $4, $5
               FROM quality.config_stages WHERE version = $1
             RETURNING n",
        )
        .bind(version)
        .bind(items)
        .bind(upstream_before)
        .bind(by)
        .bind(request_id)
        .fetch_one(self.pool())
        .await
    }

    /// Where a stage stands now.
    pub async fn set_stage(
        &self,
        version: &str,
        n: i32,
        state: &str,
        conflicts: &[Conflict],
        main: Option<&str>,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE quality.config_stages
                SET state = $3, conflicts = $4, main_commit = COALESCE($5, main_commit)
              WHERE version = $1 AND n = $2",
        )
        .bind(version)
        .bind(n)
        .bind(state)
        .bind(serde_json::to_value(conflicts).unwrap_or_default())
        .bind(main)
        .execute(self.pool())
        .await
        .map(|_| ())
    }

    /// A stage closed by a person (`abandoned`, `undone`).
    pub async fn close_stage(
        &self,
        version: &str,
        n: i32,
        state: &str,
        by: &str,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE quality.config_stages SET state = $3, closed_by = $4, closed_at = now()
              WHERE version = $1 AND n = $2",
        )
        .bind(version)
        .bind(n)
        .bind(state)
        .bind(by)
        .execute(self.pool())
        .await
        .map(|_| ())
    }

    /// Each marked item of `version`.
    pub async fn marks(&self, version: &str) -> Result<BTreeMap<String, Mark>, sqlx::Error> {
        let sql = format!(
            "SELECT item, state, stage, by_account, to_char(at AT TIME ZONE 'UTC', {AT}) AS at
               FROM quality.config_release_items WHERE version = $1"
        );
        let rows = sqlx::query(&sql)
            .bind(version)
            .fetch_all(self.pool())
            .await?;
        rows.iter()
            .map(|r| {
                Ok((
                    r.try_get("item")?,
                    Mark {
                        state: r.try_get("state")?,
                        stage: r.try_get("stage")?,
                        by: r.try_get("by_account")?,
                        at: r.try_get("at")?,
                    },
                ))
            })
            .collect()
    }

    /// Items marked `state` (`loaded` with its stage, `set_aside`).
    pub async fn mark(
        &self,
        version: &str,
        items: &[String],
        state: &str,
        stage: Option<i32>,
        by: &str,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "INSERT INTO quality.config_release_items (version, item, state, stage, by_account)
             SELECT $1, i, $3, $4, $5 FROM unnest($2::text[]) AS i
             ON CONFLICT (version, item) DO UPDATE
                SET state = EXCLUDED.state, stage = EXCLUDED.stage,
                    by_account = EXCLUDED.by_account, at = now()",
        )
        .bind(version)
        .bind(items)
        .bind(state)
        .bind(stage)
        .bind(by)
        .execute(self.pool())
        .await
        .map(|_| ())
    }

    /// Items back to pending.
    pub async fn unmark(&self, version: &str, items: &[String]) -> Result<(), sqlx::Error> {
        sqlx::query(
            "DELETE FROM quality.config_release_items WHERE version = $1 AND item = ANY ($2)",
        )
        .bind(version)
        .bind(items)
        .execute(self.pool())
        .await
        .map(|_| ())
    }

    /// A staged release's state, `main`'s and `config/upstream`'s commits.
    pub async fn staged_state(
        &self,
        version: &str,
        state: &str,
        upstream: Option<&str>,
        main: Option<&str>,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE quality.configuration_releases
                SET state = $2, upstream_commit = COALESCE($3, upstream_commit),
                    main_commit = COALESCE($4, main_commit),
                    decided_at = CASE WHEN $2 = 'applied' THEN now() ELSE decided_at END
              WHERE version = $1",
        )
        .bind(version)
        .bind(state)
        .bind(upstream)
        .bind(main)
        .execute(self.pool())
        .await
        .map(|_| ())
    }

    /// `config/upstream` moved back to `commit` (an undone or abandoned
    /// stage).
    pub async fn upstream_moved(&self, version: &str, commit: &str) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE quality.configuration_releases SET upstream_commit = $2 WHERE version = $1",
        )
        .bind(version)
        .bind(commit)
        .execute(self.pool())
        .await
        .map(|_| ())
    }

    /// A stage asked the agent to import the release's dashboards.
    pub async fn request_dashboards(&self, version: &str) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE quality.configuration_releases SET dashboards_requested_at = now()
              WHERE version = $1",
        )
        .bind(version)
        .execute(self.pool())
        .await
        .map(|_| ())
    }

    /// The names of the campaigns and the release schedules here.
    pub async fn made_extras(&self) -> Result<(Vec<String>, Vec<String>), sqlx::Error> {
        let campaigns = sqlx::query_scalar("SELECT name FROM quality.campaigns")
            .fetch_all(self.pool())
            .await?;
        let schedules = sqlx::query_scalar(
            "SELECT release_name FROM quality.schedules WHERE release_name IS NOT NULL",
        )
        .fetch_all(self.pool())
        .await?;
        Ok((campaigns, schedules))
    }

    /// The sources declared here (decision 0025).
    pub async fn declared_names(&self) -> Result<Vec<String>, sqlx::Error> {
        sqlx::query_scalar("SELECT name FROM quality.declared_sources")
            .fetch_all(self.pool())
            .await
    }

    /// The sources saved here.
    pub async fn saved_sources(&self) -> Result<Vec<String>, sqlx::Error> {
        sqlx::query_scalar("SELECT name FROM quality.sources")
            .fetch_all(self.pool())
            .await
    }
}

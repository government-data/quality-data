//! The configuration releases on PostgreSQL (`quality.configuration_releases`,
//! `quality.configuration_checks`).

use sqlx::{PgPool, Row};

use chrono::{DateTime, Utc};

use super::extras::{parsed_campaign, parsed_schedule};
use super::{Conflict, Declared, Extras, Record, Submission};

/// The releases' table.
#[derive(Debug, Clone)]
pub struct ReleaseStore {
    pool: PgPool,
}

const COLUMNS: &str = "version, sha256, repository, source_tag, source_commit, operator, state,
    datasets, conflicts, reason, upstream_commit, main_commit, dashboards,
    to_char(received_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS received_at,
    decided_by,
    to_char(dashboards_requested_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"')
        AS dashboards_requested_at,
    contents IS NOT NULL AS staged";

fn record(r: &sqlx::postgres::PgRow) -> Result<Record, sqlx::Error> {
    let conflicts: serde_json::Value = r.try_get("conflicts")?;
    Ok(Record {
        version: r.try_get("version")?,
        sha256: r.try_get("sha256")?,
        repository: r.try_get("repository")?,
        source_tag: r.try_get("source_tag")?,
        source_commit: r.try_get("source_commit")?,
        operator: r.try_get("operator")?,
        state: r.try_get("state")?,
        datasets: r.try_get("datasets")?,
        conflicts: serde_json::from_value(conflicts).unwrap_or_default(),
        reason: r.try_get("reason")?,
        upstream_commit: r.try_get("upstream_commit")?,
        main_commit: r.try_get("main_commit")?,
        dashboards: r.try_get("dashboards")?,
        received_at: r.try_get("received_at")?,
        decided_by: r.try_get("decided_by")?,
        dashboards_requested_at: r.try_get("dashboards_requested_at")?,
        staged: r.try_get("staged")?,
    })
}

impl ReleaseStore {
    /// The database it keeps releases in.
    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// The release `version`, if received.
    pub async fn get(&self, version: &str) -> Result<Option<Record>, sqlx::Error> {
        let sql =
            format!("SELECT {COLUMNS} FROM quality.configuration_releases WHERE version = $1");
        let row = sqlx::query(&sql)
            .bind(version)
            .fetch_optional(&self.pool)
            .await?;
        row.as_ref().map(record).transpose()
    }

    /// The releases, newest received first.
    pub async fn list(&self, limit: i64) -> Result<Vec<Record>, sqlx::Error> {
        let sql = format!(
            "SELECT {COLUMNS} FROM quality.configuration_releases
              ORDER BY received_at DESC, version DESC LIMIT $1"
        );
        let rows = sqlx::query(&sql).bind(limit).fetch_all(&self.pool).await?;
        rows.iter().map(record).collect()
    }

    /// The repository of the last release applied, if any.
    pub async fn last_repository(&self) -> Result<Option<String>, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT repository FROM quality.configuration_releases
              WHERE state IN ('applied', 'pending_approval')
              ORDER BY received_at DESC LIMIT 1",
        )
        .fetch_optional(&self.pool)
        .await
    }

    /// A release received, with its first state.
    pub async fn insert(
        &self,
        s: &Submission,
        state: &str,
        reason: Option<&str>,
    ) -> Result<(), sqlx::Error> {
        let datasets: Vec<String> = s.datasets.iter().map(|d| d.dataset.clone()).collect();
        sqlx::query(
            "INSERT INTO quality.configuration_releases
                (version, sha256, repository, source_tag, source_commit, operator, state,
                 datasets, reason, extras, sources)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
        )
        .bind(&s.version)
        .bind(&s.sha256)
        .bind(&s.repository)
        .bind(&s.source_tag)
        .bind(&s.source_commit)
        .bind(&s.operator)
        .bind(state)
        .bind(&datasets)
        .bind(reason)
        .bind((!s.extras.is_empty()).then(|| serde_json::json!(s.extras)))
        .bind((!s.sources.is_empty()).then(|| {
            serde_json::json!(s
                .sources
                .iter()
                .map(|x| (x.name.clone(), x.yaml.clone()))
                .collect::<std::collections::BTreeMap<_, _>>())
        }))
        .execute(&self.pool)
        .await
        .map(|_| ())
    }

    /// The source files the release `version` carried, by name (none for
    /// a release received before they were kept).
    pub async fn sources(
        &self,
        version: &str,
    ) -> Result<std::collections::BTreeMap<String, String>, sqlx::Error> {
        let v: Option<serde_json::Value> = sqlx::query_scalar(
            "SELECT sources FROM quality.configuration_releases WHERE version = $1",
        )
        .bind(version)
        .fetch_optional(&self.pool)
        .await?
        .flatten();
        Ok(v.and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default())
    }

    /// The map form's documents the release `version` carries.
    pub async fn documents(
        &self,
        version: &str,
        documents: &[crate::form_documents::DocumentIn],
    ) -> Result<(), sqlx::Error> {
        crate::form_documents::keep(&self.pool, version, documents).await
    }

    /// The campaigns and schedules the release `version` carries.
    pub async fn extras(&self, version: &str) -> Result<Extras, sqlx::Error> {
        let v: Option<serde_json::Value> = sqlx::query_scalar(
            "SELECT extras FROM quality.configuration_releases WHERE version = $1",
        )
        .bind(version)
        .fetch_optional(&self.pool)
        .await?
        .flatten();
        Ok(v.and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default())
    }

    /// The release's campaigns and schedules that do not exist made, now
    /// that it is on `main`: a campaign as a draft by `by` (none of its
    /// name, in any case), a schedule as written (none of its file's
    /// name). Those made, by name; one no longer valid is left out.
    pub async fn make_extras(
        &self,
        e: &Extras,
        by: &str,
        now: DateTime<Utc>,
    ) -> Result<(Vec<String>, Vec<String>), sqlx::Error> {
        let mut campaigns = Vec::new();
        for c in &e.campaigns {
            // Checked with the release, its datasets too.
            let Ok(checked) = parsed_campaign(c) else {
                continue;
            };
            let taken: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM quality.campaigns WHERE lower(name) = lower($1))",
            )
            .bind(&checked.name)
            .fetch_one(&self.pool)
            .await?;
            if taken {
                continue;
            }
            let mut tx = self.pool.begin().await?;
            match crate::campaigns::store::create(&mut tx, &checked, by).await {
                Ok(_) => {
                    tx.commit().await?;
                    campaigns.push(checked.name);
                }
                Err(crate::campaigns::store::StoreError::Database(e)) => return Err(e),
                Err(_) => continue,
            }
        }
        let mut schedules = Vec::new();
        for s in &e.schedules {
            let Ok((spec, first)) = parsed_schedule(s, now) else {
                continue;
            };
            let made =
                crate::schedule_store::create_from_release(&self.pool, &spec, first, &s.name)
                    .await?;
            if made {
                schedules.push(s.name.clone());
            }
        }
        Ok((campaigns, schedules))
    }

    /// Where the release landed: a draft with its conflicts, or `main`.
    pub async fn landed(
        &self,
        version: &str,
        state: &str,
        upstream: &str,
        main: Option<&str>,
        conflicts: &[Conflict],
    ) -> Result<(), sqlx::Error> {
        let conflicts = serde_json::to_value(conflicts).unwrap_or_default();
        sqlx::query(
            "UPDATE quality.configuration_releases
                SET state = $2, upstream_commit = $3, main_commit = $4, conflicts = $5,
                    decided_at = CASE WHEN $2 = 'applied' THEN now() ELSE decided_at END
              WHERE version = $1",
        )
        .bind(version)
        .bind(state)
        .bind(upstream)
        .bind(main)
        .bind(conflicts)
        .execute(&self.pool)
        .await
        .map(|_| ())
    }

    /// A person's decision: applied (with `main`'s commit), discarded,
    /// restored.
    pub async fn decide(
        &self,
        version: &str,
        state: &str,
        main: Option<&str>,
        by: &str,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE quality.configuration_releases
                SET state = $2, main_commit = COALESCE($3, main_commit),
                    decided_at = now(), decided_by = $4
              WHERE version = $1",
        )
        .bind(version)
        .bind(state)
        .bind(main)
        .bind(by)
        .execute(&self.pool)
        .await
        .map(|_| ())
    }

    /// Who decided, as said after the decision (the update agent's
    /// machine and the operator who ran `qd config`).
    pub async fn decided_by(&self, version: &str, by: &str) -> Result<(), sqlx::Error> {
        sqlx::query("UPDATE quality.configuration_releases SET decided_by = $2 WHERE version = $1")
            .bind(version)
            .bind(by)
            .execute(&self.pool)
            .await
            .map(|_| ())
    }

    /// The conflicts still open on a draft.
    pub async fn set_conflicts(&self, version: &str, c: &[Conflict]) -> Result<(), sqlx::Error> {
        sqlx::query("UPDATE quality.configuration_releases SET conflicts = $2 WHERE version = $1")
            .bind(version)
            .bind(serde_json::to_value(c).unwrap_or_default())
            .execute(&self.pool)
            .await
            .map(|_| ())
    }

    /// Every draft waiting but `version`: superseded. Their versions.
    pub async fn supersede_others(&self, version: &str) -> Result<Vec<String>, sqlx::Error> {
        sqlx::query_scalar(
            "UPDATE quality.configuration_releases SET state = 'superseded', decided_at = now()
              WHERE state IN ('pending_approval', 'staged') AND version <> $1 RETURNING version",
        )
        .bind(version)
        .fetch_all(&self.pool)
        .await
    }

    /// What the module imported of the release's dashboards.
    pub async fn dashboards(
        &self,
        version: &str,
        sha256: &str,
        dashboards: &serde_json::Value,
    ) -> Result<bool, sqlx::Error> {
        let done = sqlx::query(
            "UPDATE quality.configuration_releases SET dashboards = $3
              WHERE version = $1 AND sha256 = $2",
        )
        .bind(version)
        .bind(sha256)
        .bind(dashboards)
        .execute(&self.pool)
        .await?;
        Ok(done.rows_affected() > 0)
    }

    /// The last compile check of `main` after an update.
    pub async fn last_check(&self) -> Result<Option<serde_json::Value>, sqlx::Error> {
        let row = sqlx::query(
            "SELECT platform_version, main_commit, problems,
                    to_char(checked_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS at
               FROM quality.configuration_checks ORDER BY checked_at DESC LIMIT 1",
        )
        .fetch_optional(&self.pool)
        .await?;
        row.map(|r| {
            Ok(serde_json::json!({
                "platform_version": r.try_get::<String, _>("platform_version")?,
                "main_commit": r.try_get::<Option<String>, _>("main_commit")?,
                "problems": r.try_get::<serde_json::Value, _>("problems")?,
                "checked_at": r.try_get::<String, _>("at")?,
            }))
        })
        .transpose()
    }

    /// Whether `main` was checked with `platform_version` already.
    pub async fn checked(&self, platform_version: &str) -> Result<bool, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM quality.configuration_checks WHERE platform_version = $1)",
        )
        .bind(platform_version)
        .fetch_one(&self.pool)
        .await
    }

    /// The compile check of `main` with `platform_version`.
    pub async fn record_check(
        &self,
        platform_version: &str,
        main: Option<&str>,
        problems: &serde_json::Value,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "INSERT INTO quality.configuration_checks (platform_version, main_commit, problems)
             VALUES ($1, $2, $3) ON CONFLICT (platform_version) DO NOTHING",
        )
        .bind(platform_version)
        .bind(main)
        .bind(problems)
        .execute(&self.pool)
        .await
        .map(|_| ())
    }

    /// Whether the source `name` is on this installation.
    /// The release's declared sources kept, each with the version that
    /// last declared it. A source that exists is left as it is.
    pub async fn declare(&self, version: &str, sources: &[Declared]) -> Result<(), sqlx::Error> {
        for d in sources {
            sqlx::query(
                "INSERT INTO quality.declared_sources (name, driver, fields, version)
                 VALUES ($1, $2, $3, $4)
                 ON CONFLICT (name) DO UPDATE SET driver = EXCLUDED.driver,
                     fields = EXCLUDED.fields, version = EXCLUDED.version, declared_at = now()",
            )
            .bind(&d.name)
            .bind(&d.driver)
            .bind(serde_json::json!(d.fields))
            .bind(version)
            .execute(&self.pool)
            .await?;
        }
        Ok(())
    }

    pub async fn source_exists(&self, name: &str) -> Result<bool, sqlx::Error> {
        crate::source_store::exists(&self.pool, name).await
    }
    /// The newest release applied (the base "Cambios por exportar" compare
    /// `main` with, decision 0111 point 6), if any.
    pub async fn last_applied(&self) -> Result<Option<Record>, sqlx::Error> {
        let sql = format!(
            "SELECT {COLUMNS} FROM quality.configuration_releases
              WHERE state IN ('applied', 'staged') AND upstream_commit IS NOT NULL
              ORDER BY received_at DESC, version DESC LIMIT 1"
        );
        let row = sqlx::query(&sql).fetch_optional(&self.pool).await?;
        row.as_ref().map(record).transpose()
    }

    /// An export recorded: its files `{dataset, file, path, sha256}`, never
    /// their text.
    pub async fn record_export(
        &self,
        id: uuid::Uuid,
        main_commit: &str,
        datasets: &[String],
        files: &serde_json::Value,
        by: &str,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "INSERT INTO quality.config_exports (id, main_commit, datasets, files, by_account)
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(id)
        .bind(main_commit)
        .bind(datasets)
        .bind(files)
        .bind(by)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The sha256 each of `dataset`'s files had when last exported, by its
    /// repository path (the newest export of each file wins).
    pub async fn exported(
        &self,
        dataset: &str,
    ) -> Result<std::collections::BTreeMap<String, String>, sqlx::Error> {
        let rows: Vec<(serde_json::Value,)> = sqlx::query_as(
            "SELECT files FROM quality.config_exports WHERE $1 = ANY (datasets)
              ORDER BY created_at DESC",
        )
        .bind(dataset)
        .fetch_all(&self.pool)
        .await?;
        let mut out = std::collections::BTreeMap::new();
        for (files,) in rows {
            for f in files.as_array().into_iter().flatten() {
                let (Some(d), Some(path), Some(sha)) = (
                    f["dataset"].as_str(),
                    f["path"].as_str(),
                    f["sha256"].as_str(),
                ) else {
                    continue;
                };
                if d == dataset {
                    out.entry(path.to_string())
                        .or_insert_with(|| sha.to_string());
                }
            }
        }
        Ok(out)
    }

    /// When and by whom `dataset` was last exported.
    pub async fn last_export(
        &self,
        dataset: &str,
    ) -> Result<Option<(String, Option<String>)>, sqlx::Error> {
        sqlx::query_as(
            "SELECT to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"'),
                    by_account
               FROM quality.config_exports WHERE $1 = ANY (datasets)
              ORDER BY created_at DESC LIMIT 1",
        )
        .bind(dataset)
        .fetch_optional(&self.pool)
        .await
    }
}

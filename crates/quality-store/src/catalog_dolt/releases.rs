//! An entity's configuration releases in the catalog (quality-sdk decision
//! 0024, core decision 0096): the branch `config/upstream` that only
//! releases write (each release one commit, the files as delivered, made
//! at the database's first commit), and a release reaching `main` through
//! Dolt's three-way merge with the previous release as the base (one file
//! is one row: the merge is per file, `tools/verify/dolt-config-merge.sh`
//! in quality-sdk):
//!
//! - on an empty catalog, `main` takes `config/upstream` at once;
//! - otherwise a draft `config/release-<version>` is `main` merged with
//!   `config/upstream`; a file changed on both sides is a conflict, kept as
//!   the installation has it until a steward chooses.
//!
//! Before a release lands on `main`, `main` is tagged
//! `config/before-<version>`; restoring is one forward commit.

use sqlx::Row;

use super::{DatasetImport, DoltCatalog, Merged, SCHEMA};

/// The branch only releases write.
pub const UPSTREAM: &str = "config/upstream";
/// A release's draft is `config/release-<version>`.
pub const RELEASE_PREFIX: &str = "config/release-";

/// The tag of `main` before `version` landed.
pub fn before_tag(version: &str) -> String {
    format!("config/before-{version}")
}

/// The draft branch of `version`.
pub fn release_branch(version: &str) -> String {
    format!("{RELEASE_PREFIX}{version}")
}

/// A file changed on both sides since the last release: the name `mapping`
/// is the dataset's mapping, any other a rules file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileConflict {
    pub dataset: String,
    pub file: String,
    /// The last release's text; `None` if it had no such file.
    pub base: Option<String>,
    /// The installation's; `None` if it deleted it.
    pub local: Option<String>,
    /// This release's; `None` if it deletes it.
    pub release: Option<String>,
}

type Conn = sqlx::pool::PoolConnection<sqlx::MySql>;

/// A version as a Dolt name part: digits, letters, `.`, `-`, `+`.
pub(super) fn check_version(version: &str) -> Result<(), sqlx::Error> {
    let ok = !version.is_empty()
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'));
    if ok {
        Ok(())
    } else {
        Err(sqlx::Error::Protocol(format!(
            "unexpected version {version:?}"
        )))
    }
}

pub(super) async fn checkout(conn: &mut Conn, branch: &str) -> Result<(), sqlx::Error> {
    sqlx::query("CALL DOLT_CHECKOUT(?)")
        .bind(branch)
        .execute(&mut **conn)
        .await
        .map(|_| ())
}

async fn branch_exists(conn: &mut Conn, branch: &str) -> Result<bool, sqlx::Error> {
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM dolt_branches WHERE name = ?")
        .bind(branch)
        .fetch_one(&mut **conn)
        .await?;
    Ok(n > 0)
}

pub(super) async fn hash_of(conn: &mut Conn, reference: &str) -> Result<String, sqlx::Error> {
    sqlx::query_scalar("SELECT HASHOF(?)")
        .bind(reference)
        .fetch_one(&mut **conn)
        .await
}

impl DoltCatalog {
    /// Writes a release on `config/upstream` as delivered: every dataset,
    /// mapping and rules file replaced by the release's, one commit by
    /// `author` (none if nothing changed). The branch is made at the
    /// database's first commit, before any table: what the installation
    /// had before its first release is its own. Its commit after.
    pub async fn write_upstream(
        &self,
        database: &str,
        datasets: &[DatasetImport<'_>],
        sources: &[(&str, &str)],
        author: &str,
        message: &str,
    ) -> Result<String, sqlx::Error> {
        let (pool, _entry) = self.pool(database).await?;
        let mut conn = pool.acquire().await?;
        checkout(&mut conn, "main").await?;
        if !branch_exists(&mut conn, UPSTREAM).await? {
            let first: String =
                sqlx::query_scalar("SELECT commit_hash FROM dolt_log ORDER BY date ASC LIMIT 1")
                    .fetch_one(&mut *conn)
                    .await?;
            sqlx::query("CALL DOLT_BRANCH(?, ?)")
                .bind(UPSTREAM)
                .bind(first)
                .execute(&mut *conn)
                .await?;
        }
        checkout(&mut conn, UPSTREAM).await?;
        for sql in SCHEMA {
            sqlx::query(sql).execute(&mut *conn).await?;
        }
        for sql in [
            "DELETE FROM rules",
            "DELETE FROM mappings",
            "DELETE FROM datasets",
        ] {
            sqlx::query(sql).execute(&mut *conn).await?;
        }
        for d in datasets {
            sqlx::query("INSERT INTO datasets (name, description) VALUES (?, ?)")
                .bind(d.dataset)
                .bind(d.description)
                .execute(&mut *conn)
                .await?;
            sqlx::query("INSERT INTO mappings (dataset, body) VALUES (?, ?)")
                .bind(d.dataset)
                .bind(d.mapping)
                .execute(&mut *conn)
                .await?;
            for (file, body) in d.rules {
                sqlx::query("INSERT INTO rules (dataset, file, body) VALUES (?, ?, ?)")
                    .bind(d.dataset)
                    .bind(file)
                    .bind(body)
                    .execute(&mut *conn)
                    .await?;
            }
        }
        // The sources' documents (quality decision 0115): the release's,
        // its table made only once a release carries one.
        let documents: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM information_schema.tables
              WHERE table_schema = DATABASE() AND table_name = 'sources'",
        )
        .fetch_one(&mut *conn)
        .await?;
        if documents > 0 || !sources.is_empty() {
            sqlx::query(super::sources::SOURCES_SCHEMA)
                .execute(&mut *conn)
                .await?;
            sqlx::query("DELETE FROM sources")
                .execute(&mut *conn)
                .await?;
            for (name, body) in sources {
                sqlx::query("INSERT INTO sources (name, body) VALUES (?, ?)")
                    .bind(name)
                    .bind(body)
                    .execute(&mut *conn)
                    .await?;
            }
        }
        let changed: i64 = sqlx::query_scalar("SELECT count(*) FROM dolt_status")
            .fetch_one(&mut *conn)
            .await?;
        if changed > 0 {
            sqlx::query("CALL DOLT_COMMIT('-Am', ?, '--author', ?)")
                .bind(message)
                .bind(author)
                .execute(&mut *conn)
                .await?;
        }
        hash_of(&mut conn, UPSTREAM).await
    }

    /// `config/upstream` moved back to `commit` (an earlier commit of its
    /// own), when it is at `expected` now: what a stage wrote is taken off
    /// the branch rather than written over, so the next merge into `main`
    /// reads the release's changes again (core decision 0114). Whether it
    /// moved; `false` (nothing done) when the branch is elsewhere.
    pub async fn upstream_reset(
        &self,
        database: &str,
        commit: &str,
        expected: &str,
    ) -> Result<bool, sqlx::Error> {
        let (pool, _entry) = self.pool(database).await?;
        let mut conn = pool.acquire().await?;
        checkout(&mut conn, "main").await?;
        if !branch_exists(&mut conn, UPSTREAM).await?
            || hash_of(&mut conn, UPSTREAM).await? != expected
        {
            return Ok(false);
        }
        checkout(&mut conn, UPSTREAM).await?;
        let reset = sqlx::query("CALL DOLT_RESET('--hard', ?)")
            .bind(commit)
            .execute(&mut *conn)
            .await;
        checkout(&mut conn, "main").await?;
        reset.map(|_| true)
    }

    /// `main` tagged `config/before-<version>` (once), then merged with
    /// `config/upstream` as `author`: an empty catalog's first release.
    /// `main`'s commit after.
    pub async fn upstream_to_main(
        &self,
        database: &str,
        version: &str,
        author: &str,
        message: &str,
    ) -> Result<Merged, sqlx::Error> {
        check_version(version)?;
        let (pool, _entry) = self.pool(database).await?;
        let mut conn = pool.acquire().await?;
        checkout(&mut conn, "main").await?;
        tag_before(&mut conn, version).await?;
        merge_into_main(&mut conn, UPSTREAM, author, message).await
    }

    /// The draft of a release: `config/release-<version>` made from `main`
    /// and merged with `config/upstream` in one transaction; each file
    /// changed on both sides is kept as the installation has it and listed.
    /// A draft already made is read again (its conflicts are the core's to
    /// keep). Its commit and the conflicts.
    pub async fn release_draft(
        &self,
        database: &str,
        version: &str,
        author: &str,
        message: &str,
    ) -> Result<(String, Vec<FileConflict>), sqlx::Error> {
        check_version(version)?;
        let branch = release_branch(version);
        let (pool, _entry) = self.pool(database).await?;
        let mut conn = pool.acquire().await?;
        checkout(&mut conn, "main").await?;
        if branch_exists(&mut conn, &branch).await? {
            return Ok((hash_of(&mut conn, &branch).await?, Vec::new()));
        }
        sqlx::query("CALL DOLT_BRANCH(?)")
            .bind(&branch)
            .execute(&mut *conn)
            .await?;
        checkout(&mut conn, &branch).await?;
        sqlx::query("SET @@dolt_allow_commit_conflicts = 1")
            .execute(&mut *conn)
            .await?;
        sqlx::query("START TRANSACTION").execute(&mut *conn).await?;
        let merged = draft_merge(&mut conn, author, message).await;
        let done = match merged {
            Ok(conflicts) => {
                sqlx::query("COMMIT").execute(&mut *conn).await?;
                Ok((hash_of(&mut conn, &branch).await?, conflicts))
            }
            Err(e) => {
                sqlx::query("ROLLBACK").execute(&mut *conn).await?;
                Err(e)
            }
        };
        sqlx::query("SET @@dolt_allow_commit_conflicts = 0")
            .execute(&mut *conn)
            .await?;
        if done.is_err() {
            checkout(&mut conn, "main").await?;
            let _ = sqlx::query("CALL DOLT_BRANCH('-D', ?)")
                .bind(&branch)
                .execute(&mut *conn)
                .await;
        }
        done
    }

    /// A conflict's file on the draft set to `body` (`None` deletes it),
    /// one commit by `author`. The draft's commit after.
    pub async fn resolve_release_file(
        &self,
        database: &str,
        version: &str,
        dataset: &str,
        file: &str,
        body: Option<&str>,
        author: &str,
    ) -> Result<Option<String>, sqlx::Error> {
        check_version(version)?;
        let branch = release_branch(version);
        let (pool, _entry) = self.pool(database).await?;
        let mut conn = pool.acquire().await?;
        checkout(&mut conn, "main").await?;
        if !branch_exists(&mut conn, &branch).await? {
            return Ok(None);
        }
        checkout(&mut conn, &branch).await?;
        let (delete, put) = if file == "mapping" {
            (
                "DELETE FROM mappings WHERE dataset = ?",
                "REPLACE INTO mappings (dataset, body) VALUES (?, ?)",
            )
        } else {
            (
                "DELETE FROM rules WHERE dataset = ? AND file = ?",
                "REPLACE INTO rules (dataset, body, file) VALUES (?, ?, ?)",
            )
        };
        let mut q = sqlx::query(delete).bind(dataset);
        if file != "mapping" {
            q = q.bind(file);
        }
        q.execute(&mut *conn).await?;
        if let Some(body) = body {
            let mut q = sqlx::query(put).bind(dataset).bind(body);
            if file != "mapping" {
                q = q.bind(file);
            }
            q.execute(&mut *conn).await?;
        }
        let changed: i64 = sqlx::query_scalar("SELECT count(*) FROM dolt_status")
            .fetch_one(&mut *conn)
            .await?;
        if changed > 0 {
            sqlx::query("CALL DOLT_COMMIT('-Am', ?, '--author', ?)")
                .bind(format!("configuration {version}: {dataset}/{file} chosen"))
                .bind(author)
                .execute(&mut *conn)
                .await?;
        }
        Ok(Some(hash_of(&mut conn, &branch).await?))
    }

    /// Approves a release's draft: `main` tagged `config/before-<version>`
    /// (once), then the draft merged into it (`--no-ff`) as `author` and
    /// deleted. With conflicts (`main` changed meanwhile), rolled back.
    pub async fn approve_release(
        &self,
        database: &str,
        version: &str,
        author: &str,
        message: &str,
    ) -> Result<Merged, sqlx::Error> {
        check_version(version)?;
        let branch = release_branch(version);
        let (pool, _entry) = self.pool(database).await?;
        let mut conn = pool.acquire().await?;
        checkout(&mut conn, "main").await?;
        if !branch_exists(&mut conn, &branch).await? {
            return Ok(Merged::NotFound);
        }
        tag_before(&mut conn, version).await?;
        let merged = merge_into_main(&mut conn, &branch, author, message).await?;
        if matches!(merged, Merged::Merged(_)) {
            sqlx::query("CALL DOLT_BRANCH('-D', ?)")
                .bind(&branch)
                .execute(&mut *conn)
                .await?;
        }
        Ok(merged)
    }
}

/// `main` tagged `config/before-<version>`, unless it is already.
async fn tag_before(conn: &mut Conn, version: &str) -> Result<(), sqlx::Error> {
    let tag = before_tag(version);
    let there: i64 = sqlx::query_scalar("SELECT count(*) FROM dolt_tags WHERE tag_name = ?")
        .bind(&tag)
        .fetch_one(&mut **conn)
        .await?;
    if there == 0 {
        sqlx::query("CALL DOLT_TAG(?, 'main')")
            .bind(&tag)
            .execute(&mut **conn)
            .await?;
    }
    Ok(())
}

/// `branch` merged into `main` (the connection on it) in a transaction;
/// rolled back with conflicts.
async fn merge_into_main(
    conn: &mut Conn,
    branch: &str,
    author: &str,
    message: &str,
) -> Result<Merged, sqlx::Error> {
    sqlx::query("SET @@dolt_allow_commit_conflicts = 1")
        .execute(&mut **conn)
        .await?;
    sqlx::query("START TRANSACTION")
        .execute(&mut **conn)
        .await?;
    let merged = sqlx::query("CALL DOLT_MERGE(?, '--no-ff', '-m', ?, '--author', ?)")
        .bind(branch)
        .bind(message)
        .bind(author)
        .fetch_one(&mut **conn)
        .await;
    let conflicts: i64 = match &merged {
        Ok(row) => row.try_get(2)?,
        Err(_) => 0,
    };
    let outcome = if merged.is_err() || conflicts > 0 {
        let tables: Vec<String> = sqlx::query_scalar("SELECT `table` FROM dolt_conflicts")
            .fetch_all(&mut **conn)
            .await
            .unwrap_or_default();
        sqlx::query("ROLLBACK").execute(&mut **conn).await?;
        merged?;
        Merged::Conflicts(tables)
    } else {
        sqlx::query("COMMIT").execute(&mut **conn).await?;
        Merged::Merged(hash_of(conn, "main").await?)
    };
    sqlx::query("SET @@dolt_allow_commit_conflicts = 0")
        .execute(&mut **conn)
        .await?;
    Ok(outcome)
}

/// Inside the draft's transaction: `config/upstream` merged; each file
/// conflict listed and resolved as the installation has it; committed.
async fn draft_merge(
    conn: &mut Conn,
    author: &str,
    message: &str,
) -> Result<Vec<FileConflict>, sqlx::Error> {
    let merged = sqlx::query("CALL DOLT_MERGE(?, '--no-ff', '-m', ?, '--author', ?)")
        .bind(UPSTREAM)
        .bind(message)
        .bind(author)
        .fetch_one(&mut **conn)
        .await?;
    // Without conflicts the merge made its commit.
    let count: i64 = merged.try_get(2)?;
    if count == 0 {
        return Ok(Vec::new());
    }
    let schema: i64 = sqlx::query_scalar("SELECT count(*) FROM dolt_schema_conflicts")
        .fetch_one(&mut **conn)
        .await?;
    if schema > 0 {
        return Err(sqlx::Error::Protocol(
            "the release's tables conflict with the catalog's".into(),
        ));
    }
    let mut conflicts = Vec::new();
    let rows = sqlx::query(
        "SELECT COALESCE(our_dataset, their_dataset, base_dataset) AS dataset,
                COALESCE(our_file, their_file, base_file) AS file,
                base_body, our_body, their_body
           FROM dolt_conflicts_rules",
    )
    .fetch_all(&mut **conn)
    .await
    .unwrap_or_default();
    for r in &rows {
        conflicts.push(conflict_of(r, None)?);
    }
    let rows = sqlx::query(
        "SELECT COALESCE(our_dataset, their_dataset, base_dataset) AS dataset,
                base_body, our_body, their_body
           FROM dolt_conflicts_mappings",
    )
    .fetch_all(&mut **conn)
    .await
    .unwrap_or_default();
    for r in &rows {
        conflicts.push(conflict_of(r, Some("mapping"))?);
    }
    // Kept as the installation has them: the working set is `ours`.
    // A source's document changed on both sides stays as the
    // installation has it too (quality decision 0115).
    for table in ["rules", "mappings", "datasets", "sources"] {
        let _ = sqlx::query(&format!("DELETE FROM dolt_conflicts_{table}"))
            .execute(&mut **conn)
            .await;
    }
    sqlx::query("CALL DOLT_COMMIT('-Am', ?, '--author', ?)")
        .bind(message)
        .bind(author)
        .execute(&mut **conn)
        .await?;
    conflicts.sort_by(|a, b| (&a.dataset, &a.file).cmp(&(&b.dataset, &b.file)));
    Ok(conflicts)
}

fn conflict_of(r: &sqlx::mysql::MySqlRow, file: Option<&str>) -> Result<FileConflict, sqlx::Error> {
    Ok(FileConflict {
        dataset: r.try_get("dataset")?,
        file: match file {
            Some(f) => f.to_string(),
            None => r.try_get("file")?,
        },
        base: r.try_get("base_body")?,
        local: r.try_get("our_body")?,
        release: r.try_get("their_body")?,
    })
}

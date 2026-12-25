//! A source's document in the catalog (quality decision 0115): its
//! `monitoring:` settings, one row per source in `sources`, written on
//! `main` as one commit by the person who saved it. The table is made on
//! its first write, as the others.

use sqlx::Row;

use super::DoltCatalog;

/// The sources' documents.
pub(super) const SOURCES_SCHEMA: &str = "CREATE TABLE IF NOT EXISTS sources (
        name VARCHAR(128) PRIMARY KEY,
        body LONGTEXT NOT NULL)";

impl DoltCatalog {
    /// The source's document on `main`; `None` without one.
    pub async fn source_document(
        &self,
        database: &str,
        source: &str,
    ) -> Result<Option<String>, sqlx::Error> {
        let (pool, _entry) = self.pool(database).await?;
        // Asked first: a missing table read would be logged as an error by
        // Dolt on every load judged (and fire `errors_logged`).
        let tables: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM information_schema.tables
              WHERE table_schema = DATABASE() AND table_name = 'sources'",
        )
        .fetch_one(&pool)
        .await?;
        if tables == 0 {
            return Ok(None);
        }
        match sqlx::query("SELECT body FROM sources WHERE name = ?")
            .bind(source)
            .fetch_optional(&pool)
            .await
        {
            Ok(row) => row.map(|r| r.try_get("body")).transpose(),
            Err(sqlx::Error::Database(e)) if e.message().contains("table not found") => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// The source's document at `reference` (`main`, a branch or a
    /// commit, as `AS OF` reads them); `None` without one, or without the
    /// table there.
    pub async fn source_document_at(
        &self,
        database: &str,
        reference: &str,
        source: &str,
    ) -> Result<Option<String>, sqlx::Error> {
        // Dolt takes no parameter in `AS OF`: a branch's or commit's name
        // of letters, digits and `-_/.` only.
        if reference.is_empty()
            || !reference
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_/.".contains(c))
        {
            return Err(sqlx::Error::Protocol(format!(
                "unexpected reference {reference:?}"
            )));
        }
        let (pool, _entry) = self.pool(database).await?;
        let sql = format!("SELECT body FROM sources AS OF '{reference}' WHERE name = ?");
        match sqlx::query(&sql).bind(source).fetch_optional(&pool).await {
            Ok(row) => row.map(|r| r.try_get("body")).transpose(),
            Err(sqlx::Error::Database(e)) if e.message().contains("table not found") => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Writes the source's document on `main` as `author` (`Name
    /// <email>`); `main`'s commit after it (the same if nothing changed).
    pub async fn save_source_document(
        &self,
        database: &str,
        source: &str,
        body: &str,
        author: &str,
    ) -> Result<String, sqlx::Error> {
        let (pool, _entry) = self.pool(database).await?;
        let mut conn = pool.acquire().await?;
        sqlx::query("CALL DOLT_CHECKOUT('main')")
            .execute(&mut *conn)
            .await?;
        sqlx::query(SOURCES_SCHEMA).execute(&mut *conn).await?;
        sqlx::query("REPLACE INTO sources (name, body) VALUES (?, ?)")
            .bind(source)
            .bind(body)
            .execute(&mut *conn)
            .await?;
        let changed: i64 = sqlx::query_scalar("SELECT count(*) FROM dolt_status")
            .fetch_one(&mut *conn)
            .await?;
        if changed > 0 {
            sqlx::query("CALL DOLT_COMMIT('-Am', ?, '--author', ?)")
                .bind(format!("catalog: monitoring of the source {source}"))
                .bind(author)
                .execute(&mut *conn)
                .await?;
        }
        sqlx::query_scalar("SELECT HASHOF('main')")
            .fetch_one(&mut *conn)
            .await
    }
}

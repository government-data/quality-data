//! Going back from a configuration release (core decision 0096): every
//! file the release changed restored to what `main` had before it, from
//! the tag `config/before-<version>`, as one forward commit; never a reset
//! of `main`.

use sqlx::Row;

use super::releases::{before_tag, check_version, checkout, hash_of};
use super::DoltCatalog;

type Conn = sqlx::pool::PoolConnection<sqlx::MySql>;

impl DoltCatalog {
    /// Restores, on `main`, every file the release changed between
    /// `config/before-<version>` and `landed` (the commit it landed in) to
    /// the tag's text: one forward commit by `author`; `main`'s commit
    /// after, `None` if the tag is not there.
    pub async fn restore_release(
        &self,
        database: &str,
        version: &str,
        landed: &str,
        author: &str,
    ) -> Result<Option<String>, sqlx::Error> {
        check_version(version)?;
        if landed.is_empty() || !landed.chars().all(|c| c.is_ascii_alphanumeric()) {
            return Err(sqlx::Error::Protocol(format!(
                "unexpected commit {landed:?}"
            )));
        }
        let tag = before_tag(version);
        let (pool, _entry) = self.pool(database).await?;
        let mut conn = pool.acquire().await?;
        checkout(&mut conn, "main").await?;
        let tagged: i64 = sqlx::query_scalar("SELECT count(*) FROM dolt_tags WHERE tag_name = ?")
            .bind(&tag)
            .fetch_one(&mut *conn)
            .await?;
        if tagged == 0 {
            return Ok(None);
        }
        restore_rows(&mut conn, &tag, landed).await?;
        let changed: i64 = sqlx::query_scalar("SELECT count(*) FROM dolt_status")
            .fetch_one(&mut *conn)
            .await?;
        if changed > 0 {
            sqlx::query("CALL DOLT_COMMIT('-Am', ?, '--author', ?)")
                .bind(format!("restore configuration before {version}"))
                .bind(author)
                .execute(&mut *conn)
                .await?;
        }
        Ok(Some(hash_of(&mut conn, "main").await?))
    }
}

/// Every mapping and rules file that differs between `tag` and `landed`,
/// set on the working set to the tag's text (deleted if it had none).
async fn restore_rows(conn: &mut Conn, tag: &str, landed: &str) -> Result<(), sqlx::Error> {
    let rules = sqlx::query(&format!(
        "SELECT COALESCE(to_dataset, from_dataset) AS dataset, COALESCE(to_file, from_file) AS file
           FROM DOLT_DIFF('{tag}', '{landed}', 'rules')"
    ))
    .fetch_all(&mut **conn)
    .await?;
    for r in &rules {
        let (dataset, file): (String, String) = (r.try_get("dataset")?, r.try_get("file")?);
        sqlx::query("DELETE FROM rules WHERE dataset = ? AND file = ?")
            .bind(&dataset)
            .bind(&file)
            .execute(&mut **conn)
            .await?;
        let back = sqlx::query(&format!(
            "INSERT INTO rules (dataset, file, body)
             SELECT dataset, file, body FROM rules AS OF '{tag}' WHERE dataset = ? AND file = ?"
        ))
        .bind(&dataset)
        .bind(&file)
        .execute(&mut **conn)
        .await;
        absent_at_tag(back)?;
    }
    let mappings = sqlx::query(&format!(
        "SELECT COALESCE(to_dataset, from_dataset) AS dataset
           FROM DOLT_DIFF('{tag}', '{landed}', 'mappings')"
    ))
    .fetch_all(&mut **conn)
    .await?;
    for r in &mappings {
        let dataset: String = r.try_get("dataset")?;
        for (table, key) in [("mappings", "dataset"), ("datasets", "name")] {
            sqlx::query(&format!("DELETE FROM {table} WHERE {key} = ?"))
                .bind(&dataset)
                .execute(&mut **conn)
                .await?;
            let back = sqlx::query(&format!(
                "INSERT INTO {table} SELECT * FROM {table} AS OF '{tag}' WHERE {key} = ?"
            ))
            .bind(&dataset)
            .execute(&mut **conn)
            .await;
            absent_at_tag(back)?;
        }
    }
    Ok(())
}

/// A table the tag does not have (the catalog was empty then): nothing to
/// put back.
fn absent_at_tag<T>(done: Result<T, sqlx::Error>) -> Result<(), sqlx::Error> {
    match done {
        Ok(_) => Ok(()),
        Err(sqlx::Error::Database(e)) if e.message().contains("not found") => Ok(()),
        Err(e) => Err(e),
    }
}

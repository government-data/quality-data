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

/// A dataset's `(dataset, mapping, [(file, body)])` in a snapshot.
pub(crate) type SnapshotDataset = (String, String, Vec<(String, String)>);

/// Every dataset's files and every source's document at a reference.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CatalogSnapshot {
    /// `(dataset, mapping, [(file, body)])`, by dataset.
    pub datasets: Vec<SnapshotDataset>,
    /// `(source, document)`, by source.
    pub sources: Vec<(String, String)>,
}

impl DoltCatalog {
    /// What `reference` (a branch or a commit) holds: every mapping with
    /// its rules, every source's document (core decision 0114). Empty
    /// without the reference or the tables there.
    pub async fn snapshot_at(
        &self,
        database: &str,
        reference: &str,
    ) -> Result<CatalogSnapshot, sqlx::Error> {
        // Dolt takes no parameter in `AS OF`: a branch's or commit's name.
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
        let missing = |e: &sqlx::Error| match e {
            sqlx::Error::Database(d) => {
                d.message().contains("table not found")
                    || d.message().contains("branch not found")
                    || d.message().contains("not found")
            }
            _ => false,
        };
        let read = |sql: String| {
            let pool = pool.clone();
            async move { sqlx::query(&sql).fetch_all(&pool).await }
        };
        let mappings = match read(format!(
            "SELECT dataset, body FROM mappings AS OF '{reference}' ORDER BY dataset"
        ))
        .await
        {
            Ok(rows) => rows,
            Err(e) if missing(&e) => return Ok(CatalogSnapshot::default()),
            Err(e) => return Err(e),
        };
        let rules = read(format!(
            "SELECT dataset, file, body FROM rules AS OF '{reference}' ORDER BY dataset, file"
        ))
        .await?;
        let mut out = CatalogSnapshot::default();
        for m in &mappings {
            let dataset: String = m.try_get("dataset")?;
            let files = rules
                .iter()
                .filter(|r| r.try_get::<String, _>("dataset").ok().as_deref() == Some(&dataset))
                .map(|r| Ok((r.try_get("file")?, r.try_get("body")?)))
                .collect::<Result<_, sqlx::Error>>()?;
            out.datasets.push((dataset, m.try_get("body")?, files));
        }
        out.sources = match read(format!(
            "SELECT name, body FROM sources AS OF '{reference}' ORDER BY name"
        ))
        .await
        {
            Ok(rows) => rows
                .iter()
                .map(|r| Ok((r.try_get("name")?, r.try_get("body")?)))
                .collect::<Result<_, sqlx::Error>>()?,
            Err(e) if missing(&e) => Vec::new(),
            Err(e) => return Err(e),
        };
        Ok(out)
    }
}

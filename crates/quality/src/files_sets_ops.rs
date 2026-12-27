//! What a person does with a set and its files (decision 0114, amendment of
//! 2026-12-24): accept a changed file (a new version of the set's format,
//! or, for values only, the same one), discard it, rename or delete the
//! set (refused while a dataset maps it), and choose what a cut does with
//! a changed file. The routes audit; this is the store.

use quality_files::sets::{self, Verdict};
use quality_files::Layout;
use sqlx::PgPool;

use crate::files_api::LakeFiles;
use crate::files_sets::{self, Sample, Set};

/// Why an action is refused, as the API names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// No such set, or no current file of that name in it.
    NotFound,
    /// The file has no change to accept or discard.
    NotChanged,
    /// The file cannot be read as a format: discard it or save the set's
    /// format again (`cannot_accept`).
    CannotAccept(&'static str),
    /// Datasets map the set (named).
    InUse(Vec<String>),
    /// A set of that name exists.
    Exists,
    Store(String),
}

impl From<sqlx::Error> for Refused {
    fn from(e: sqlx::Error) -> Self {
        Self::Store(e.to_string())
    }
}

/// What accepting did: the version that reads the file now, and whether
/// it is new (the set's table then has its new columns).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accepted {
    pub version: i32,
    pub new_version: bool,
}

async fn current(pool: &PgPool, source: &str, s: &Set, name: &str) -> Result<String, Refused> {
    crate::files::current(pool, source, &s.folder, name)
        .await?
        .filter(|_| s.rule().takes(&s.folder, name))
        .ok_or(Refused::NotFound)
}

async fn found(pool: &PgPool, source: &str, series: &str, part: &str) -> Result<Set, Refused> {
    files_sets::set(pool, source, series, part)
        .await?
        .ok_or(Refused::NotFound)
}

async fn changed_check(
    pool: &PgPool,
    source: &str,
    s: &Set,
    (name, sha256): (&str, &str),
) -> Result<quality_files::sets::Change, Refused> {
    let checks = files_sets::checks(pool, source, Some((&s.series, &s.part))).await?;
    checks
        .get(&(s.series.clone(), s.part.clone()))
        .and_then(|c| c.iter().find(|c| c.name == name && c.sha256 == sha256))
        .and_then(files_sets::Check::changed)
        .ok_or(Refused::NotChanged)
}

/// The file's own format, read now: a text file detected afresh, a
/// workbook's sheet of the set's name detected again.
fn format_of(newest: &Layout, sample: &Sample) -> Result<Layout, Refused> {
    // A fixed-width plano's positions are a person's: its change is a new
    // version written in the layout's editor.
    if newest.fixed_width() {
        return Err(Refused::CannotAccept("fixed_width_edit"));
    }
    match sample {
        Sample::Text(head) => {
            quality_files::detect(head).map_err(|_| Refused::CannotAccept("file_unreadable"))
        }
        Sample::Book(bytes) => {
            let name = newest
                .sheet()
                .ok_or(Refused::CannotAccept("file_unreadable"))?;
            let sheet = quality_files::sheet::read(bytes, name)
                .map_err(|_| Refused::CannotAccept("file_unreadable"))?
                .ok_or(Refused::CannotAccept("sheet_gone"))?;
            quality_files::sheet::detect(&sheet, quality_files::sheet::SheetHints::default())
                .map_err(|_| Refused::CannotAccept("file_unreadable"))
        }
    }
}

/// Accepts the change of `name` in a set: values only → read under the
/// newest version (bad values to the rejects); otherwise a new version
/// from the file, its columns' types kept where the set has them, the
/// set's table widened and its listing queued. The other changed files of
/// the set are checked again (the new version may read them).
pub async fn accept(
    pool: &PgPool,
    store: &dyn LakeFiles,
    (source, series, part): (&str, &str, &str),
    name: &str,
    by: &str,
) -> Result<Accepted, Refused> {
    let s = found(pool, source, series, part).await?;
    let sha256 = current(pool, source, &s, name).await?;
    let change = changed_check(pool, source, &s, (name, &sha256)).await?;
    let (newest_n, newest, _) = s.versions.first().cloned().ok_or(Refused::NotFound)?;
    if change.drift_only() {
        resolve(
            pool,
            (source, &s),
            (name, &sha256),
            ("accepted", Some(newest_n)),
            by,
        )
        .await?;
        return Ok(Accepted {
            version: newest_n,
            new_version: false,
        });
    }
    let key = crate::files::key_of(pool, source, &s.folder, name, &sha256)
        .await?
        .ok_or(Refused::NotFound)?;
    let sample = files_sets::sample(store, &key)
        .await
        .map_err(Refused::Store)?
        .ok_or(Refused::NotFound)?;
    let mut version = sets::accepted(&newest, &format_of(&newest, &sample)?);
    version.confirm_all(by, &chrono::Utc::now().to_rfc3339());
    if crate::files_layouts::invalid(&version).is_some() {
        return Err(Refused::CannotAccept("layout_columns"));
    }
    let probe = Set {
        versions: vec![(newest_n + 1, version.clone(), String::new())],
        ..s.clone()
    };
    if let Verdict::Changed(c) = files_sets::judge(&probe, &sample) {
        if !c.drift_only() {
            return Err(Refused::CannotAccept("file_unreadable"));
        }
    }
    let table = sets::table_of(&s.table, &version);
    let n = newest_n + 1;
    let mut tx = pool.begin().await?;
    files_sets::add_version(
        &mut tx,
        (source, series, part),
        n,
        &version,
        (Some(name), by),
    )
    .await?;
    sqlx::query(
        "UPDATE quality.source_file_layouts SET layout = $4, fingerprint = $5, saved_at = now()
          WHERE source = $1 AND series = $2 AND part = $3",
    )
    .bind(source)
    .bind(series)
    .bind(part)
    .bind(sqlx::types::Json(&table))
    .bind(crate::files::layout_fingerprint(&table))
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "DELETE FROM quality.file_checks
          WHERE source = $1 AND series = $2 AND part = $3 AND state = 'changed'
            AND NOT (name = $4 AND sha256 = $5)",
    )
    .bind(source)
    .bind(series)
    .bind(part)
    .bind(name)
    .bind(&sha256)
    .execute(&mut *tx)
    .await?;
    crate::source_tables::queue(&mut tx, source).await?;
    tx.commit().await?;
    resolve(
        pool,
        (source, &s),
        (name, &sha256),
        ("accepted", Some(n)),
        by,
    )
    .await?;
    tracing::info!(
        source,
        series,
        part,
        file = name,
        version = n,
        "a file's change accepted"
    );
    recheck(pool, store, (source, series, part)).await;
    Ok(Accepted {
        version: n,
        new_version: true,
    })
}

/// The set's other changed files judged again now under its new version
/// (a file it reads is read; one still changed is not logged again).
async fn recheck(pool: &PgPool, store: &dyn LakeFiles, (source, series, part): (&str, &str, &str)) {
    if let Err(e) = files_sets::check_pending(pool, source, store, Some((series, part)), 200).await
    {
        tracing::warn!(source, series, part, "a set's files checked again: {e}");
    }
}

/// Discards a changed file: never read by a cut of the set.
pub async fn discard(
    pool: &PgPool,
    (source, series, part): (&str, &str, &str),
    name: &str,
    by: &str,
) -> Result<(), Refused> {
    let s = found(pool, source, series, part).await?;
    let sha256 = current(pool, source, &s, name).await?;
    changed_check(pool, source, &s, (name, &sha256)).await?;
    resolve(pool, (source, &s), (name, &sha256), ("discarded", None), by).await?;
    tracing::info!(
        source,
        series,
        part,
        file = name,
        "a changed file discarded"
    );
    Ok(())
}

async fn resolve(
    pool: &PgPool,
    (source, s): (&str, &Set),
    (name, sha256): (&str, &str),
    (state, version): (&str, Option<i32>),
    by: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE quality.file_checks
            SET state = $6, version = $7, resolved_by = $8, resolved_at = now()
          WHERE source = $1 AND series = $2 AND part = $3 AND name = $4 AND sha256 = $5",
    )
    .bind(source)
    .bind(&s.series)
    .bind(&s.part)
    .bind(name)
    .bind(sha256)
    .bind(state)
    .bind(version)
    .bind(by)
    .execute(pool)
    .await?;
    Ok(())
}

/// The datasets whose mapping reads the set's table (`series.part`) of
/// `source`; a mapping that does not parse counts when it names the
/// source (nothing is changed blindly).
pub fn mapped_by(
    mappings: &[crate::catalog::DatasetMapping],
    source: &str,
    (series, part): (&str, &str),
) -> Vec<String> {
    let table = format!("{series}.{part}").to_lowercase();
    mappings
        .iter()
        .filter(|m| match crate::mapping::Mapping::parse(&m.yaml) {
            Ok(x) => x
                .from
                .is_some_and(|f| f.value.source == source && f.value.table.to_lowercase() == table),
            Err(_) => m.yaml.contains(source),
        })
        .map(|m| m.dataset.clone())
        .collect()
}

const SET_TABLES: [&str; 5] = [
    "source_file_layouts",
    "source_file_layout_versions",
    "file_checks",
    "layout_changes",
    "file_conversions",
];

/// Renames a set (its series; a text file's part goes with it): its
/// versions and verdicts follow; its conversions are made again under the
/// new name (their objects stay where they were until the source goes).
pub async fn rename(
    pool: &PgPool,
    (source, series, part): (&str, &str, &str),
    to: &str,
    in_use: Vec<String>,
) -> Result<(String, String), Refused> {
    if !in_use.is_empty() {
        return Err(Refused::InUse(in_use));
    }
    let s = found(pool, source, series, part).await?;
    let to_part = if s.part == s.series { to } else { &s.part };
    if files_sets::set(pool, source, to, to_part).await?.is_some() {
        return Err(Refused::Exists);
    }
    let mut tx = pool.begin().await?;
    sqlx::query(
        "DELETE FROM quality.file_conversions WHERE source = $1 AND series = $2 AND part = $3",
    )
    .bind(source)
    .bind(series)
    .bind(part)
    .execute(&mut *tx)
    .await?;
    for table in &SET_TABLES[..4] {
        sqlx::query(&format!(
            "UPDATE quality.{table} SET series = $4, part = $5
              WHERE source = $1 AND series = $2 AND part = $3"
        ))
        .bind(source)
        .bind(series)
        .bind(part)
        .bind(to)
        .bind(to_part)
        .execute(&mut *tx)
        .await?;
    }
    crate::source_tables::queue(&mut tx, source).await?;
    tx.commit().await?;
    Ok((to.to_string(), to_part.to_string()))
}

/// Deletes a set, its format's versions, its files' verdicts and its
/// conversions' records (its files stay where they are).
pub async fn delete(
    pool: &PgPool,
    (source, series, part): (&str, &str, &str),
    in_use: Vec<String>,
) -> Result<(), Refused> {
    if !in_use.is_empty() {
        return Err(Refused::InUse(in_use));
    }
    found(pool, source, series, part).await?;
    let mut tx = pool.begin().await?;
    for table in SET_TABLES {
        sqlx::query(&format!(
            "DELETE FROM quality.{table} WHERE source = $1 AND series = $2 AND part = $3"
        ))
        .bind(source)
        .bind(series)
        .bind(part)
        .execute(&mut *tx)
        .await?;
    }
    crate::source_tables::queue(&mut tx, source).await?;
    tx.commit().await?;
    Ok(())
}

/// What a cut does with a changed file of the set: `skip` or `stop`.
pub async fn on_change(
    pool: &PgPool,
    at: (&str, &str, &str),
    on_change: &str,
) -> Result<(), Refused> {
    set_option(pool, at, "on_change", on_change).await
}

/// When the set's datasets are cut: `schedule` or `arrival`.
pub async fn on_arrival(
    pool: &PgPool,
    at: (&str, &str, &str),
    on_arrival: &str,
) -> Result<(), Refused> {
    set_option(pool, at, "on_arrival", on_arrival).await
}

async fn set_option(
    pool: &PgPool,
    (source, series, part): (&str, &str, &str),
    column: &'static str,
    value: &str,
) -> Result<(), Refused> {
    let done = sqlx::query(&format!(
        "UPDATE quality.source_file_layouts SET {column} = $4
          WHERE source = $1 AND series = $2 AND part = $3"
    ))
    .bind(source)
    .bind(series)
    .bind(part)
    .bind(value)
    .execute(pool)
    .await?;
    if done.rows_affected() == 0 {
        return Err(Refused::NotFound);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::DatasetMapping;

    #[test]
    fn a_set_is_mapped_by_the_datasets_reading_its_table() {
        let m = |d: &str, yaml: &str| DatasetMapping {
            dataset: d.into(),
            yaml: yaml.into(),
        };
        let reads = |table: &str| {
            format!(
                "dataset: d\nsource: t\nfrom:\n  source: entregas\n  table: {table}\nfields:\n  Id: {{ column: id, type: number }}\n"
            )
        };
        let all = [
            m("a", &reads("ventas.ventas")),
            m("b", &reads("otros.otros")),
            m("c", "not: [yaml"),
        ];
        assert_eq!(
            mapped_by(&all, "entregas", ("ventas", "ventas")),
            vec!["a".to_string()]
        );
        assert!(mapped_by(&all, "otra", ("ventas", "ventas")).is_empty());
    }
}

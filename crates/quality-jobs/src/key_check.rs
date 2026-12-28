//! A key check's bundle (decision 0111, the map form's key): how unique a
//! chosen key is, as one row of counts, never a key or a value. A mapped
//! dataset's is read on its newest cut's silver, pinned, as
//! `job_sample_<d>` (a `test_rule` run); a new table's on its source, its
//! key's columns typed as silver would type them, as the source's own user
//! (a `records` run). Both count with silver's own key normalization
//! ([`quality_rules_trino::key_duplicates`]).

use quality::bundle::{Bundle, Expect};
use quality::mapping::Mapping;
use quality_rules_trino::{self as trino, Cut, TablePath, KEY_CHECK_COLUMNS};

use crate::evaluate::pin;
use crate::evaluate::source_class;
use crate::steps::Steps;
use crate::{CompileError, Job, Window};

pub use quality::map_form::key_check::KEY_READ;

fn expects() -> Expect {
    Expect::Values {
        columns: KEY_CHECK_COLUMNS
            .iter()
            .map(|c| ((*c).to_owned(), "bigint".to_owned()))
            .collect(),
        max_rows: 1,
    }
}

fn names(key: &[String]) -> Result<Vec<&String>, CompileError> {
    if key.is_empty() {
        return Err(CompileError::Incomplete("key"));
    }
    Ok(key.iter().collect())
}

/// What a mapped dataset's check reads: its silver at the cut.
#[derive(Debug, Clone)]
pub struct KeyCheckSilverInput<'a> {
    pub mapping: &'a Mapping,
    pub silver: TablePath,
    /// The cut's accepted load (`None`: rows from before loads).
    pub load: Option<&'a str>,
    /// An incremental cut's window across its loads (decision 0109).
    pub across: Option<Window<'a>>,
    /// The key's fields, in the order chosen.
    pub key: &'a [String],
}

/// A mapped dataset's check, on its cut's silver pinned.
pub fn key_check_silver(
    job: &Job<'_>,
    input: &KeyCheckSilverInput<'_>,
) -> Result<Bundle, CompileError> {
    job.dataset()?;
    let cut =
        Cut::parse(job.cut.ok_or(CompileError::Incomplete("cut"))?).map_err(trino::Error::from)?;
    let names = names(input.key)?;
    let mut steps = Steps::default();
    let silver = pin(
        &mut steps,
        &input.silver,
        "silver_snapshot",
        &cut,
        input.load,
        input.across.map(|w| w.silver()),
    )?;
    let sql = trino::key_duplicates(&silver, input.mapping, &names)?;
    steps.job_read(KEY_READ.into(), trino::Statement { sql }, expects());
    Ok(job.bundle(steps))
}

/// What a new table's check reads: its source table, and the would-be
/// mapping of its key's fields (column, type, semantic).
#[derive(Debug, Clone)]
pub struct KeyCheckSourceInput<'a> {
    pub source: &'a str,
    pub schema: &'a str,
    pub table: &'a str,
    pub mapping: &'a Mapping,
    pub key: &'a [String],
    /// Each column's type as the source's last listing names it.
    pub types: &'a [(String, String)],
}

/// A new table's check, on its source, read as the source's user.
pub fn key_check_source(
    job: &Job<'_>,
    input: &KeyCheckSourceInput<'_>,
) -> Result<Bundle, CompileError> {
    let names = names(input.key)?;
    let table = TablePath {
        catalog: format!("src_{}", input.source),
        namespace: input.schema.to_owned(),
        table: input.table.to_owned(),
    };
    let class = |column: &str| {
        let listed = input
            .types
            .iter()
            .find(|(n, _)| quality::mapping::same_name(column, n))
            .map_or("varchar", |(_, t)| t.as_str());
        source_class(listed)
    };
    let typed = trino::typed_select(input.mapping, &table.sql()?, class)?;
    let sql = trino::key_duplicates(&format!("({typed})"), input.mapping, &names)?;
    let mut steps = Steps::default();
    steps.job_read(KEY_READ.into(), trino::Statement { sql }, expects());
    steps.source_reads_last();
    Ok(job.bundle(steps))
}

#[cfg(test)]
mod tests {
    use super::*;
    use quality::bundle::RunAs;

    const MAPPING: &str = "dataset: loans\nsource: loans\nfields:\n  \
        Nit: { column: nit, type: text, semantic: document }\n  \
        Tipo: { column: tipo, type: text }\n";

    fn job(kind: &'static str) -> Job<'static> {
        Job {
            run: "0b9c6a1e-0000-4000-8000-000000000111",
            kind,
            dataset: Some("loans"),
            cut: Some("2026-12-20"),
            attempt: 1,
            run_seq: None,
            catalog_commit: None,
        }
    }

    #[test]
    fn a_datasets_check_reads_its_pinned_silver_for_counts_only() {
        let m = Mapping::parse(MAPPING).unwrap();
        let key = ["Nit".to_string(), "Tipo".to_string()];
        let input = KeyCheckSilverInput {
            mapping: &m,
            silver: TablePath {
                catalog: "lake".into(),
                namespace: "loans_silver".into(),
                table: "loans".into(),
            },
            load: Some("l1"),
            across: None,
            key: &key,
        };
        let b = key_check_silver(&job("test_rule"), &input).unwrap();
        assert!(b.well_formed());
        let read = b.statements.iter().find(|s| s.id == KEY_READ).unwrap();
        assert_eq!(read.run_as, RunAs::Job);
        assert!(!read.reads_source);
        assert!(read.sql.contains("FOR VERSION AS OF {{silver_snapshot}}"));
        assert_eq!(read.expects, expects());
        let none = KeyCheckSilverInput { key: &[], ..input };
        assert!(key_check_silver(&job("test_rule"), &none).is_err());
    }

    #[test]
    fn a_new_tables_check_types_its_source_as_silver_would() {
        let m = Mapping::parse(MAPPING).unwrap();
        let key = ["Nit".to_string()];
        let types = [("nit".to_string(), "bigint".to_string())];
        let input = KeyCheckSourceInput {
            source: "core",
            schema: "dbo",
            table: "Clientes",
            mapping: &m,
            key: &key,
            types: &types,
        };
        let mut j = job("records");
        j.dataset = None;
        j.cut = None;
        let b = key_check_source(&j, &input).unwrap();
        assert!(b.well_formed());
        let s = &b.statements[0];
        assert!(s.reads_source);
        assert!(s.sql.contains("FROM \"src_core\".\"dbo\".\"Clientes\""));
        // A number read as text drops its `.0`, as silver's derive does.
        assert!(s
            .sql
            .contains("regexp_replace(CAST(\"nit\" AS VARCHAR), '\\.0$', '')"));
        assert_eq!(s.expects, expects());
    }
}

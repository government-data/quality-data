//! A `directory` job's bundle (decision 0098, ruling 8): the advisors'
//! directory read for the core by a step of its own, before the advisors'
//! dataset's evaluate. The cut pinned as the report user (as every job
//! pins it), then each page of the directory (each code with its e-mail,
//! office and state) as a values read run as the job's own user,
//! `job_directory_<dataset>`, whose `SELECT` the engine lets run (0090
//! rulings 79 to 81 unchanged). Its rows go to the core's values route,
//! which keeps the directory and links people by e-mail.

use std::collections::BTreeMap;

use quality::advisor_links;
use quality::bundle::{Bundle, Expect};
use quality::mapping::{same_name, Mapping};
use quality_rules_trino as trino;
use quality_rules_trino::{Cut, TablePath};

use crate::evaluate::{pin, source_class};
use crate::steps::Steps;
use crate::{CompileError, Job};

/// What a directory job reads: the advisors' dataset's mapping, its layers
/// and the cut's accepted load.
#[derive(Debug, Clone)]
pub struct DirectoryInput<'a> {
    pub mapping: &'a Mapping,
    /// `None` for a dataset read from bronze (decision 0061, point 2).
    pub silver: Option<TablePath>,
    pub bronze: TablePath,
    pub load: Option<&'a str>,
    /// An incremental cut's window across its loads (decision 0109).
    pub across: Option<crate::Window<'a>>,
    /// Bronze's column types, for a dataset read from bronze.
    pub bronze_types: &'a BTreeMap<String, String>,
}

const SILVER_PIN: &str = "silver_snapshot";
const BRONZE_PIN: &str = "bronze_snapshot";

/// The directory job's bundle: the cut pinned, then its pages. A mapping
/// that is not the directory's (changed since the chain was planned) gets
/// the pin alone, harmless.
pub fn directory(job: &Job<'_>, input: &DirectoryInput<'_>) -> Result<Bundle, CompileError> {
    job.dataset()?;
    let cut =
        Cut::parse(job.cut.ok_or(CompileError::Incomplete("cut"))?).map_err(trino::Error::from)?;
    let mut steps = Steps::default();
    let relation = match &input.silver {
        Some(silver) => pin(
            &mut steps,
            silver,
            SILVER_PIN,
            &cut,
            input.load,
            input.across.map(|w| w.silver()),
        )?,
        None => {
            let bronze = pin(
                &mut steps,
                &input.bronze,
                BRONZE_PIN,
                &cut,
                input.load,
                input.across.map(|w| w.bronze()),
            )?;
            let class = |column: &str| {
                let listed = input
                    .bronze_types
                    .iter()
                    .find(|(n, _)| same_name(column, n))
                    .map_or("varchar", |(_, t)| t.as_str());
                source_class(listed)
            };
            format!(
                "({})",
                trino::typed_select(input.mapping, &format!("{bronze} b"), class)?
            )
        }
    };
    let columns: Vec<(String, String)> = trino::DIRECTORY_COLUMNS
        .iter()
        .map(|(n, t)| ((*n).to_owned(), (*t).to_owned()))
        .collect();
    for page in 0..trino::DIRECTORY_PAGES {
        let Some(read) = trino::advisor_directory(&relation, input.mapping, page)? else {
            break;
        };
        let expects = Expect::Values {
            columns: columns.clone(),
            max_rows: trino::DIRECTORY_PAGE,
        };
        steps.job_read(advisor_links::directory_page(page), read, expects);
    }
    Ok(job.bundle(steps))
}

#[cfg(test)]
#[path = "directory_tests.rs"]
mod tests;

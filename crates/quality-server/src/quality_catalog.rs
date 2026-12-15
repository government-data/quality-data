//! `quality-server quality catalog import` (decision 0021): a dataset's mapping
//! and its rules files, from YAML in git, into the catalog on Dolt as one
//! commit on `main`, only if every rules file compiles as an evaluate
//! compiles it (with the table's global rules, and the references among
//! the datasets on `main`): the first that does not is named with its rule
//! and reason. Importing the same files again makes no commit. The
//! catalog's database must exist (`infra/dolt/catalog.sh add`). Messages
//! follow the system's language (`LC_ALL`, `LC_MESSAGES`, `LANG`),
//! English by default.
//!
//! ```text
//! quality-server quality catalog import --mapping FILE RULES... [--author "Name <email>"]
//! ```

use std::path::Path;

use quality::catalog::DatasetMapping;
use quality::mapping::Mapping;
use quality::rules_compile::compile_rules;
use quality_store::catalog_dolt::{DatasetImport, DoltCatalog};
use texts::{text_in, Language};

type Failure = Box<dyn std::error::Error>;

const AUTHOR: &str = "Government Data <catalog@government-data.invalid>";

pub(crate) async fn run() -> Result<(), Failure> {
    let lang = Language::from_system();
    let usage = || -> Failure { text_in(lang, "quality.cli.catalog.usage", &[]).into() };
    let mut args = std::env::args().skip(3);
    if args.next().as_deref() != Some("import") {
        return Err(usage());
    }
    let (mut mapping, mut files) = (None, Vec::new());
    let mut author = AUTHOR.to_string();
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(usage);
        match arg.as_str() {
            "--mapping" => mapping = Some(value()?),
            "--author" => author = value()?,
            _ if arg.starts_with("--") => return Err(usage()),
            _ => files.push(arg),
        }
    }
    let path = mapping.ok_or_else(usage)?;
    let mapping_yaml = std::fs::read_to_string(&path)?;
    let parsed = Mapping::parse(&mapping_yaml)
        .map_err(|e| crate::quality::mapping_error(lang, &path, &e))?;
    let dataset = parsed.dataset.value.clone();
    let rules = rules_files(lang, &dataset, &files)?;
    let catalog = DoltCatalog::from_env()?
        .ok_or_else(|| text_in(lang, "quality.cli.catalog.noCatalog", &[]))?;
    // What would not compile for an evaluate never reaches `main`: the
    // rules with the table's global rules, their references among the
    // other datasets on `main` (decision 0090).
    let others: Vec<DatasetMapping> = catalog
        .mappings(quality::catalog::DATABASE)
        .await?
        .into_iter()
        .filter(|(d, _)| d != &dataset)
        .map(|(dataset, yaml)| DatasetMapping { dataset, yaml })
        .collect();
    let files = rules.iter().map(|(f, y)| (f.as_str(), y.as_str()));
    if let Err(e) = compile_rules(&parsed.schema(), files, Some(&others)) {
        let cause = [("cause", e.describe())];
        return Err(text_in(lang, "quality.cli.catalog.notCompiled", &cause).into());
    }
    let import = DatasetImport {
        dataset: &dataset,
        description: parsed.description.as_deref(),
        mapping: &mapping_yaml,
        rules: &rules,
    };
    let commit = catalog
        .import(quality::catalog::DATABASE, &import, &author)
        .await?;
    let count = rules.len().to_string();
    println!(
        "{}",
        text_in(
            lang,
            "quality.cli.catalog.imported",
            &[
                ("dataset", dataset.clone()),
                ("files", count),
                ("commit", commit)
            ]
        )
    );
    Ok(())
}

/// Each file as `(name, yaml)`, read as rules of `dataset`.
fn rules_files(
    lang: Language,
    dataset: &str,
    paths: &[String],
) -> Result<Vec<(String, String)>, Failure> {
    let mut rules = Vec::new();
    for path in paths {
        let yaml = std::fs::read_to_string(path)?;
        let file = quality_rules::parse(&yaml).map_err(|e| format!("{path}: {}", e.message))?;
        if file.dataset.value != dataset {
            let other = file.dataset.value.clone();
            return Err(text_in(
                lang,
                "quality.cli.catalog.otherDataset",
                &[
                    ("file", path.clone()),
                    ("dataset", other),
                    ("mapping", dataset.to_string()),
                ],
            )
            .into());
        }
        let name = Path::new(path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(path)
            .to_string();
        rules.push((name, yaml));
    }
    Ok(rules)
}

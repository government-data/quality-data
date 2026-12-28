//! `quality-server quality rules lint | explain | tidy | format` (decision 0019): the rule
//! language on local files, for people and for CI. Each rules file is
//! checked against the mapping of the dataset it names, given with
//! `--mapping` (decision 0090, ruling 63): its fields and types are the
//! schema, and its references are the other mappings given. A file is
//! read with the table's global rules beside it (`reglas_globales.yaml`
//! in its folder, decision 0045), as the catalog reads it. No data is
//! read here: a rule's examples, and a rule test, run on Trino as a
//! `rule_test` job against a chosen cut (rulings 54 and 63).
//!
//! ```text
//! quality-server quality rules lint    FILE... --mapping FILE... [--type FIELD=email]... [--lang es|en]
//! quality-server quality rules explain FILE... --mapping FILE... [--lang es|en]
//! quality-server quality rules tidy    FILE... [--check] [--lang es|en]
//! quality-server quality rules format  FILE... [--check] [--lang es|en]
//! ```
//!
//! `tidy` (decision 0041) and `format` (decision 0117, as the platform
//! writes a file) need no mapping: each rewrites the files, or with
//! `--check` names those that would change and fails.
//!
//! Messages follow the system's language (`LC_ALL`, `LC_MESSAGES`,
//! `LANG`), English by default; `--lang` chooses another.

use std::collections::BTreeMap;
use std::path::Path;

use quality::mapping::{Mapping, MappingError};
use quality_rules::check::{FieldType, Schema};
use quality_rules::lint::{format, lint_globals, lint_with, tidy, Finding, Report, Severity};
use quality_rules::model::{with_globals, GLOBAL_FILE};
use quality_rules::sql::{Table, Tables};
use quality_rules::tree::parse_expr;
use quality_rules::{explain, model::RulesFile};
use texts::{text_in, Language};

type Failure = Box<dyn std::error::Error>;

struct Options {
    command: String,
    files: Vec<String>,
    mappings: Vec<String>,
    emails: Vec<String>,
    check: bool,
    language: Language,
}

pub(crate) fn run() -> Result<(), Failure> {
    let o = options(std::env::args().skip(2).collect())?;
    if o.command == "tidy" {
        return tidy_files(&o, tidy, "tidy");
    }
    if o.command == "format" {
        return tidy_files(&o, format, "format");
    }
    let mappings = load(&o)?;
    let mut blocking = false;
    let mut examples = false;
    for path in &o.files {
        let yaml = std::fs::read_to_string(path)?;
        let (b, e) = one_file(&o, &mappings, path, &yaml)?;
        blocking |= b;
        examples |= e;
    }
    if examples {
        eprintln!(
            "{}",
            text_in(o.language, "quality.cli.examplesOnTrino", &[])
        );
    }
    if blocking {
        return Err(text_in(o.language, "quality.cli.blocked", &[]).into());
    }
    Ok(())
}

/// Each file tidied (or formatted) in place; with `--check`, only named if
/// it would change.
fn tidy_files(o: &Options, rewrite: fn(&str) -> String, command: &str) -> Result<(), Failure> {
    let mut untidy = false;
    let keys = if command == "format" {
        [
            "quality.cli.unformatted",
            "quality.cli.formatted",
            "quality.cli.unformattedFiles",
        ]
    } else {
        [
            "quality.cli.untidy",
            "quality.cli.tidied",
            "quality.cli.untidyFiles",
        ]
    };
    for path in &o.files {
        let yaml = std::fs::read_to_string(path)?;
        let tidied = rewrite(&yaml);
        if tidied == yaml {
            continue;
        }
        let file = [("file", path.clone())];
        if o.check {
            untidy = true;
            eprintln!("{}", text_in(o.language, keys[0], &file));
        } else {
            std::fs::write(path, &tidied)?;
            println!("{}", text_in(o.language, keys[1], &file));
        }
    }
    if untidy {
        return Err(text_in(o.language, keys[2], &[]).into());
    }
    Ok(())
}

/// The mappings given, by dataset.
fn load(o: &Options) -> Result<BTreeMap<String, Mapping>, Failure> {
    let mut out = BTreeMap::new();
    for path in &o.mappings {
        let mapping = Mapping::parse(&std::fs::read_to_string(path)?)
            .map_err(|e| mapping_error(o.language, path, &e))?;
        out.insert(mapping.dataset.value.clone(), mapping);
    }
    Ok(out)
}

pub(crate) fn mapping_error(language: Language, path: &str, e: &MappingError) -> String {
    let t = |key: &str, values: &[(&str, String)]| {
        text_in(language, &format!("quality.cli.mapping.{key}"), values)
    };
    match e {
        MappingError::Parse(p) => {
            let place =
                p.at.map_or(String::new(), |a| format!(":{}:{}", a.line, a.column));
            format!(
                "{path}{place}: {}",
                t("parse", &[("message", p.message.clone())])
            )
        }
        MappingError::UnknownKey { field } => {
            format!("{path}: {}", t("unknownKey", &[("field", field.clone())]))
        }
        MappingError::SameColumn { column, at } => {
            format!(
                "{path}:{}:{}: {}",
                at.line,
                at.column,
                t("sameColumn", &[("column", column.clone())])
            )
        }
        MappingError::ReadFrom { at } => {
            format!("{path}:{}:{}: {}", at.line, at.column, t("readFrom", &[]))
        }
        MappingError::Window { at } => {
            format!("{path}:{}:{}: {}", at.line, at.column, t("window", &[]))
        }
        MappingError::Load { at } => {
            format!("{path}:{}:{}: {}", at.line, at.column, t("load", &[]))
        }
        MappingError::OneField { role, field, at } | MappingError::RoleType { role, field, at } => {
            let key = match e {
                MappingError::OneField { .. } => "oneField",
                _ => "roleType",
            };
            let values = [("role", role.name().to_string()), ("field", field.clone())];
            format!("{path}:{}:{}: {}", at.line, at.column, t(key, &values))
        }
        MappingError::ActiveValues { field, at }
        | MappingError::OwnerDimension { field, at }
        | MappingError::OwnerKey { field, at } => {
            let key = match e {
                MappingError::ActiveValues { .. } => "activeValues",
                MappingError::OwnerDimension { .. } => "ownerDimension",
                _ => "ownerKey",
            };
            let values = [("field", field.clone())];
            format!("{path}:{}:{}: {}", at.line, at.column, t(key, &values))
        }
        MappingError::Owners { field } => {
            format!("{path}: {}", t("owners", &[("field", field.clone())]))
        }
        MappingError::Bucket { bucket } => {
            format!("{path}: {}", t("bucket", &[("bucket", bucket.clone())]))
        }
        MappingError::Derived { field, code, at } => {
            let values = [("field", field.clone())];
            format!("{path}:{}:{}: {}", at.line, at.column, t(code, &values))
        }
    }
}

/// The mapping's schema, with the fields `--type` names as emails.
fn schema(mapping: &Mapping, emails: &[String]) -> Schema {
    let mut s = mapping.schema();
    for (name, t) in &mut s.fields {
        if emails.contains(name) && *t == FieldType::Text {
            *t = FieldType::Email;
        }
    }
    s
}

/// The tables the file's references read: those of a dataset whose mapping
/// was given, by its name.
fn tables(file: &RulesFile, mappings: &BTreeMap<String, Mapping>) -> Tables {
    file.references
        .iter()
        .filter(|(_, r)| mappings.contains_key(&r.dataset.value))
        .filter_map(|(name, r)| {
            let filter = match &r.filter {
                Some(w) => Some(parse_expr(&w.value).ok()?),
                None => None,
            };
            let path = vec![r.dataset.value.clone()];
            Some((
                name.clone(),
                Table {
                    path,
                    filter,
                    pinned: None,
                },
            ))
        })
        .collect()
}

/// One rules file: lint always, then explain. Whether it has errors, and
/// whether it has examples (run on Trino, not here).
fn one_file(
    o: &Options,
    mappings: &BTreeMap<String, Mapping>,
    path: &str,
    yaml: &str,
) -> Result<(bool, bool), Failure> {
    let file: Option<RulesFile> = quality_rules::parse(yaml).ok();
    let schema = match &file {
        Some(f) => {
            let dataset = f.dataset.value.clone();
            let mapping = mappings.get(&dataset).ok_or_else(|| {
                text_in(o.language, "quality.cli.noMapping", &[("dataset", dataset)])
            })?;
            schema(mapping, &o.emails)
        }
        None => Schema::default(),
    };
    let globals = globals_beside(path);
    let report = linted(path, yaml, &schema, globals.as_deref());
    for f in &report.findings {
        println!("{}", finding(o.language, path, f));
    }
    let blocking = report
        .findings
        .iter()
        .any(|f| f.severity() == Severity::Error);
    let examples = !report.examples.is_empty();
    let Some(file) = file.filter(|_| !blocking) else {
        return Ok((blocking, examples));
    };
    if o.command == "explain" {
        let file = match globals
            .as_deref()
            .and_then(|g| quality_rules::parse(g).ok())
        {
            Some(g) => with_globals(&file, &g).0,
            None => file,
        };
        let tables = tables(&file, mappings);
        for rule in &report.compiled {
            println!(
                "{}\n{}\n",
                rule.id,
                explain::explain(rule, o.language, &tables).text(o.language)
            );
        }
    }
    Ok((false, examples))
}

/// The table's global rules beside `path`, `reglas_globales.yaml` in the
/// same folder (decision 0045), if there are.
fn globals_beside(path: &str) -> Option<String> {
    let dir = Path::new(path).parent()?;
    std::fs::read_to_string(dir.join(GLOBAL_FILE)).ok()
}

/// A file linted as the catalog lints it: the global rules themselves as
/// such, any other file with them.
fn linted(path: &str, yaml: &str, schema: &Schema, globals: Option<&str>) -> Report {
    if Path::new(path).file_name().and_then(|n| n.to_str()) == Some(GLOBAL_FILE) {
        lint_globals(yaml, schema)
    } else {
        lint_with(yaml, schema, globals)
    }
}

/// `file:line:column: QR003 error: <message>`, the message in `language`.
fn finding(language: Language, path: &str, f: &Finding) -> String {
    let message = quality::rules_text::message(language, f);
    let place =
        f.at.map_or(String::new(), |p| format!(":{}:{}", p.line, p.column));
    let severity = match f.severity() {
        Severity::Error => "error",
        Severity::Warning => "warning",
    };
    let severity = text_in(language, &format!("quality.cli.{severity}"), &[]);
    format!("{path}{place}: {} {severity}: {message}", f.code.id())
}

fn options(args: Vec<String>) -> Result<Options, Failure> {
    options_in(args, Language::from_system())
}

/// The options, in `system` (the system's language) unless `--lang` says.
fn options_in(args: Vec<String>, system: Language) -> Result<Options, Failure> {
    let usage = || -> Failure { text_in(system, "quality.cli.usage", &[]).into() };
    let mut it = args.into_iter();
    if it.next().as_deref() != Some("rules") {
        return Err(usage());
    }
    let command = it
        .next()
        .filter(|c| ["lint", "explain", "tidy", "format"].contains(&c.as_str()))
        .ok_or_else(usage)?;
    let mut o = Options {
        command,
        files: Vec::new(),
        mappings: Vec::new(),
        emails: Vec::new(),
        check: false,
        language: system,
    };
    while let Some(arg) = it.next() {
        let mut value = || it.next().ok_or_else(usage);
        match arg.as_str() {
            "--type" => {
                let v = value()?;
                match v.split_once('=') {
                    Some((field, "email")) => o.emails.push(field.to_string()),
                    _ => return Err(usage()),
                }
            }
            "--mapping" => o.mappings.push(value()?),
            "--check" if o.command == "tidy" || o.command == "format" => o.check = true,
            "--lang" => o.language = Language::parse(&value()?).ok_or_else(usage)?,
            flag if flag.starts_with("--") => return Err(usage()),
            _ => o.files.push(arg),
        }
    }
    if o.files.is_empty() {
        return Err(usage());
    }
    Ok(o)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|a| (*a).to_string()).collect()
    }

    /// Every example file of `dataset` linted with its mapping and the
    /// global rules beside it: the errors' codes, by file.
    fn example_errors(dataset: &str) -> Vec<(String, String)> {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples");
        let yaml = std::fs::read_to_string(format!("{root}/datasets/{dataset}.yaml")).unwrap();
        let schema = Mapping::parse(&yaml).unwrap().schema();
        let mut errors = Vec::new();
        let dir = format!("{root}/rules/{dataset}");
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path().to_string_lossy().into_owned();
            let yaml = std::fs::read_to_string(&path).unwrap();
            let report = linted(&path, &yaml, &schema, globals_beside(&path).as_deref());
            errors.extend(
                report
                    .findings
                    .iter()
                    .filter(|f| f.severity() == Severity::Error)
                    .map(|f| (path.clone(), f.code.id().to_string())),
            );
        }
        errors
    }

    #[test]
    fn the_examples_lint_with_their_tables_global_rules() {
        for dataset in ["clientes_naturales", "clientes_juridicas"] {
            assert_eq!(example_errors(dataset), [], "{dataset}");
        }
    }

    #[test]
    fn lint_speaks_the_systems_language_unless_told() {
        let lint = ["rules", "lint", "r.yaml", "--mapping", "m.yaml"];
        let o = options_in(args(&lint), Language::En).unwrap();
        assert_eq!(o.language, Language::En);
        let o = options_in(args(&lint), Language::Es).unwrap();
        assert_eq!(o.language, Language::Es);
        let mut told = lint.to_vec();
        told.extend(["--lang", "es"]);
        let o = options_in(args(&told), Language::En).unwrap();
        assert_eq!(o.language, Language::Es);
        let usage = options_in(args(&["rules"]), Language::En).err().unwrap();
        assert_eq!(
            usage.to_string(),
            text_in(Language::En, "quality.cli.usage", &[])
        );
    }
}

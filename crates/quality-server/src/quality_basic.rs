//! `quality-server quality rules basic --repo DIR [--check] [--every-field]
//! [--lang es|en]`: every mapped field of an entity's configuration
//! repository with its basic rules (the user, 2026-12-28; see
//! `quality::map_form::basic`), for people and for CI.
//!
//! Reads `DIR/catalog/dimensions.yaml` over quality's defaults (as the map
//! form proposes), each `DIR/catalog/datasets/*.yaml` and the files of
//! `DIR/catalog/rules/<dataset>/`. Writes the field files it adds rules
//! to, formatted; `--check` writes nothing and fails when a rule would be
//! added. `--every-field` also fails when a mapped field is left without
//! any rule (the entity's catalog proposes no check for its class).
//! The installation's patterns are quality's defaults, or
//! `QUALITY_SEMANTIC_PATTERNS` (JSON) as the server reads it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use quality::map_form::basic::{self, basic_rules, DatasetFiles, ENTITY_FILE};
use quality::proposal::Patterns;
use texts::{text_in, Language};

type Failure = Box<dyn std::error::Error>;

struct Options {
    repo: PathBuf,
    check: bool,
    every_field: bool,
    language: Language,
}

pub(crate) fn run() -> Result<(), Failure> {
    let o = options(std::env::args().skip(4).collect(), Language::from_system())?;
    let t = |key: &str, values: &[(&str, String)]| {
        text_in(o.language, &format!("quality.cli.basic.{key}"), values)
    };
    let entity = read_optional(&o.repo.join(ENTITY_FILE))?;
    let catalog = basic::catalog(entity.as_deref()).map_err(|e| t("catalog", &[("message", e)]))?;
    let patterns: Patterns = match std::env::var("QUALITY_SEMANTIC_PATTERNS") {
        Ok(json) if !json.trim().is_empty() => serde_json::from_str(&json)?,
        _ => Patterns::default(),
    };
    let texts = patterns.texts();
    let mut pending = false;
    let mut uncovered = false;
    for mapping_path in mappings(&o.repo)? {
        let mapping = std::fs::read_to_string(&mapping_path)?;
        let dataset = quality::mapping::Mapping::parse(&mapping)
            .map_err(|e| {
                crate::quality::mapping_error(o.language, &mapping_path.to_string_lossy(), &e)
            })?
            .dataset
            .value;
        let dir = o.repo.join("catalog/rules").join(&dataset);
        let files = DatasetFiles {
            mapping,
            rules: rules_in(&dir)?,
        };
        let out = basic_rules(&dataset, &files, &catalog, &texts)?;
        let d = || ("dataset", dataset.clone());
        println!(
            "{}",
            t(
                "summary",
                &[
                    d(),
                    ("fields", out.fields.to_string()),
                    ("before", out.covered_before.to_string()),
                    ("after", (out.fields - out.uncovered.len()).to_string()),
                    ("added", out.added.len().to_string()),
                ],
            )
        );
        for a in &out.added {
            let key = if o.check { "wouldAdd" } else { "added" };
            println!(
                "  {}",
                t(key, &[("rule", a.id.clone()), ("field", a.field.clone())])
            );
        }
        for s in &out.skipped {
            eprintln!(
                "  {}",
                t(
                    "skipped",
                    &[("rule", s.id.clone()), ("errors", s.errors.join(", "))]
                )
            );
        }
        if !out.uncovered.is_empty() {
            let key = if o.every_field {
                "uncovered"
            } else {
                "uncoveredNote"
            };
            eprintln!("  {}", t(key, &[("fields", out.uncovered.join(", "))]));
            uncovered |= o.every_field;
        }
        pending |= !out.added.is_empty();
        if !o.check {
            for (file, text) in &out.files.rules {
                if files.rules.get(file) != Some(text) {
                    std::fs::write(dir.join(file), text)?;
                }
            }
        }
    }
    if o.check && pending {
        return Err(t("missing", &[]).into());
    }
    if uncovered {
        return Err(t("notEveryField", &[]).into());
    }
    Ok(())
}

fn read_optional(path: &Path) -> Result<Option<String>, Failure> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Every mapping of the repository, by path.
fn mappings(repo: &Path) -> Result<Vec<PathBuf>, Failure> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(repo.join("catalog/datasets"))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "yaml"))
        .collect();
    out.sort();
    Ok(out)
}

/// A dataset's rules files by name; none when it has no folder.
fn rules_in(dir: &Path) -> Result<BTreeMap<String, String>, Failure> {
    let mut out = BTreeMap::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Ok(out);
    };
    for e in entries.filter_map(Result::ok) {
        let path = e.path();
        if path.extension().is_some_and(|x| x == "yaml") {
            let name = e.file_name().to_string_lossy().into_owned();
            out.insert(name, std::fs::read_to_string(&path)?);
        }
    }
    Ok(out)
}

fn options(args: Vec<String>, system: Language) -> Result<Options, Failure> {
    let usage = || -> Failure { text_in(system, "quality.cli.basic.usage", &[]).into() };
    let mut o = Options {
        repo: PathBuf::new(),
        check: false,
        every_field: false,
        language: system,
    };
    let mut it = args.into_iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--repo" => o.repo = PathBuf::from(it.next().ok_or_else(usage)?),
            "--check" => o.check = true,
            "--every-field" => o.every_field = true,
            "--lang" => {
                o.language = Language::parse(&it.next().ok_or_else(usage)?).ok_or_else(usage)?
            }
            _ => return Err(usage()),
        }
    }
    if o.repo.as_os_str().is_empty() {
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

    #[test]
    fn the_repository_is_required_and_flags_are_read() {
        assert!(options(args(&[]), Language::En).is_err());
        assert!(options(args(&["--what"]), Language::En).is_err());
        let o = options(
            args(&["--repo", "x", "--check", "--every-field", "--lang", "es"]),
            Language::En,
        )
        .unwrap();
        assert!(o.check && o.every_field);
        assert_eq!(o.repo, PathBuf::from("x"));
        assert_eq!(o.language, Language::Es);
    }
}

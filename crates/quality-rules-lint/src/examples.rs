//! A rule's examples (decision 0033, point 7): which rules have examples
//! to run, and what keeps them from running (a field the dataset lacks, a
//! value that does not fit its field's type). Lint builds no query: the
//! examples run on the engine through a rule's test; the DuckDB queries
//! the tests run are `duckdb_examples`' (feature `duckdb-examples`).

use std::collections::BTreeMap;

use quality_rules_compile::{Compiled, FieldType, Schema};
use quality_rules_model::{Records, RulesFile, Text};
use quality_rules_sql::{Engine, Tables};

use super::{Code, Finding};

/// What an example declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Expected {
    Fails,
    Passes,
    Skips,
}

impl Expected {
    /// The rule's result it declares: fails `true`, passes `false`, skips none.
    pub fn result(self) -> Option<bool> {
        match self {
            Self::Fails => Some(true),
            Self::Passes => Some(false),
            Self::Skips => None,
        }
    }

    /// Its text's key.
    pub fn key(self) -> &'static str {
        match self {
            Self::Fails => "quality.lint.example.fails",
            Self::Passes => "quality.lint.example.passes",
            Self::Skips => "quality.lint.example.skips",
        }
    }
}

pub(crate) type Record = BTreeMap<String, Option<Text>>;

/// One rule's examples that can run: its rows in order, each with what it
/// declares and its place among those of its kind. Lint itself needs only
/// the rule; where they are and their rows are for the DuckDB queries the
/// tests build (feature `duckdb-examples`).
pub(crate) struct RuleExamples<'a> {
    pub(crate) rule: &'a Compiled,
    #[cfg(feature = "duckdb-examples")]
    pub(crate) at: quality_rules_model::Position,
    #[cfg(feature = "duckdb-examples")]
    pub(crate) rows: Vec<(&'a Record, Expected, usize)>,
}

/// The rules' examples that can run, and why the others cannot.
pub(crate) fn checked<'a>(
    file: &'a RulesFile,
    schema: &Schema,
    compiled: &'a [Compiled],
) -> (Vec<RuleExamples<'a>>, Vec<Finding>) {
    let mut out = Vec::new();
    let mut findings = Vec::new();
    for c in compiled {
        let Some(rule) = super::rule_of(file, &c.id) else {
            continue;
        };
        let Some(examples) = &rule.examples else {
            continue;
        };
        let at = examples.at;
        let mut rows: Vec<(&Record, Expected, usize)> = Vec::new();
        for (records, kind) in [
            (&examples.value.fails, Expected::Fails),
            (&examples.value.passes, Expected::Passes),
            (&examples.value.skips, Expected::Skips),
        ] {
            rows.extend(
                applicable(records, c)
                    .into_iter()
                    .enumerate()
                    .map(|(i, r)| (r, kind, i + 1)),
            );
        }
        let unknown: Vec<&String> = rows
            .iter()
            .flat_map(|(r, ..)| r.keys())
            .filter(|k| !schema.fields.contains_key(*k))
            .collect();
        if let Some(name) = unknown.first() {
            findings.push(
                Finding::new(Code::UnknownField, Some(&c.id), Some(at))
                    .with("name", (*name).clone()),
            );
            continue;
        }
        if rows.is_empty() {
            continue;
        }
        match runnable(c, schema, &rows) {
            Ok(()) => out.push(RuleExamples {
                rule: c,
                #[cfg(feature = "duckdb-examples")]
                at,
                #[cfg(feature = "duckdb-examples")]
                rows,
            }),
            Err(value) => findings.push(
                Finding::new(Code::BadValue, Some(&c.id), Some(at))
                    .with("parameter", "examples")
                    .with("value", value),
            ),
        }
    }
    (out, findings)
}

/// A rule over several fields runs only the examples that name its field.
fn applicable<'a>(records: &'a Records, c: &Compiled) -> Vec<&'a Record> {
    records
        .all()
        .into_iter()
        .filter(|r| c.field.as_ref().is_none_or(|f| r.contains_key(f)))
        .collect()
}

/// The rule writes as the engine's SQL with no reference resolved, and
/// every value fits its field's type; else what does not.
fn runnable(
    c: &Compiled,
    schema: &Schema,
    rows: &[(&Record, Expected, usize)],
) -> Result<(), String> {
    quality_rules_sql::rule(c, Engine::Trino, &Tables::new()).map_err(|e| format!("{e:?}"))?;
    for (record, ..) in rows {
        for (name, t) in &schema.fields {
            if let Some(Some(v)) = record.get(name) {
                literal(*t, v)?;
            }
        }
    }
    Ok(())
}

/// A value as a SQL literal of its field's type, or the value that does
/// not fit it.
pub(crate) fn literal(t: FieldType, v: &Text) -> Result<String, String> {
    let s = &v.0;
    match t {
        FieldType::Text | FieldType::Email => {
            quality_rules_sql::quote_text(s).map_err(|_| s.clone())
        }
        FieldType::Number if s.trim().parse::<f64>().is_ok() => Ok(s.trim().to_string()),
        FieldType::Date if is_date(s.trim()) => Ok(format!("DATE '{}'", s.trim())),
        FieldType::Boolean if s.trim().parse::<bool>().is_ok() => Ok(s.trim().to_string()),
        _ => Err(s.clone()),
    }
}

fn is_date(d: &str) -> bool {
    let b = d.as_bytes();
    b.len() == 10
        && b.iter().enumerate().all(|(i, c)| {
            if i == 4 || i == 7 {
                *c == b'-'
            } else {
                c.is_ascii_digit()
            }
        })
}

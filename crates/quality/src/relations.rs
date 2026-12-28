//! A table's relations to other tables, as its rules say them: each of
//! its global rules' `references:` (the other dataset, its key and `where`)
//! and the table's fields the rules join to it, derived from the rules
//! that use the reference by its key:
//!
//! - a rule checking one field against it (`in` / `not_in: { reference:
//!   asesores.CodigoEscalaAsesor }`);
//! - an expression calling `in_reference(CodAsesor,
//!   'asesores.CodigoEscalaAsesor')` (`fails`, `when`, `population`, `if`,
//!   `then`).
//!
//! A reference no rule uses that way joins no field one can tell ("not
//! derivable"). The owners' link proposes its field the same way
//! ([`crate::owners_dashboard::joined`]).

use quality_rules::model::{parse, Fields, Rule, RulesFile, ValueSet};
use quality_rules::tree::{parse_expr, Expr, Function, Literal};

/// A reference the global rules declare.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Declared {
    pub name: String,
    pub dataset: String,
    pub key: String,
    /// Its `where`, as written.
    pub filter: Option<String>,
}

/// The references `globals` declares, by name; none if it does not read.
pub fn declared(globals: Option<&str>) -> Vec<Declared> {
    let Some(file) = globals.and_then(|g| parse(g).ok()) else {
        return Vec::new();
    };
    declared_in(&file)
}

fn declared_in(file: &RulesFile) -> Vec<Declared> {
    file.references
        .iter()
        .map(|(name, r)| Declared {
            name: name.clone(),
            dataset: r.dataset.value.clone(),
            key: r.key.value.clone(),
            filter: r.filter.as_ref().map(|f| f.value.clone()),
        })
        .collect()
}

/// A rule joining one of the table's fields to a reference by its key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Use {
    pub field: String,
    pub reference: String,
    /// The rule's id.
    pub rule: String,
    /// Said by `in` / `not_in` (a domain check), not by an expression.
    pub domain: bool,
}

/// `name.column` as (name, column).
fn split(reference: &str) -> Option<(&str, &str)> {
    reference.split_once('.')
}

/// Every join of `files` (the table's rules files' YAML) to one of
/// `references` by its key, in the files' order.
pub fn uses<'a, I>(files: I, references: &[Declared]) -> Vec<Use>
where
    I: IntoIterator<Item = &'a str>,
{
    let by_key = |reference: &str| -> Option<&Declared> {
        let (name, column) = split(reference)?;
        references
            .iter()
            .find(|d| d.name == name && d.key == column)
    };
    let mut out = Vec::new();
    for yaml in files {
        let Ok(file) = parse(yaml) else { continue };
        for rule in &file.rules {
            rule_uses(rule, &by_key, &mut out);
        }
    }
    out
}

fn rule_uses<'r>(rule: &Rule, by_key: &dyn Fn(&str) -> Option<&'r Declared>, out: &mut Vec<Use>) {
    let id = &rule.id.value;
    let mut push = |field: &str, reference: &Declared, domain: bool| {
        let new = Use {
            field: field.to_owned(),
            reference: reference.name.clone(),
            rule: id.clone(),
            domain,
        };
        if !out.contains(&new) {
            out.push(new);
        }
    };
    for set in [&rule.in_, &rule.not_in].into_iter().flatten() {
        let ValueSet::Reference { reference } = &set.value else {
            continue;
        };
        let (Some(d), Some(Fields::One(field))) =
            (by_key(reference), rule.field.as_ref().map(|f| &f.value))
        else {
            continue;
        };
        push(field, d, true);
    }
    let texts = [
        &rule.fails,
        &rule.when,
        &rule.population,
        &rule.if_,
        &rule.then,
    ];
    for text in texts.into_iter().flatten() {
        let Ok(expr) = parse_expr(&text.value) else {
            continue;
        };
        for node in expr.walk() {
            let Expr::Call {
                function: Function::InReference,
                args,
            } = node
            else {
                continue;
            };
            let [Expr::Field(field), Expr::Literal(Literal::Text(reference))] = args.as_slice()
            else {
                continue;
            };
            if let Some(d) = by_key(reference) {
                push(field, d, false);
            }
        }
    }
}

/// A reference with the table's fields joined to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Relation {
    pub reference: Declared,
    /// The table's fields the rules join to it, each once, in the order
    /// first met; empty: not derivable.
    pub fields: Vec<String>,
    /// The rules that say it, each once.
    pub rules: Vec<String>,
}

/// The table's relations: each reference of `globals` with what `files`
/// (every rules file, the global one included) join to it.
pub fn relations<'a, I>(globals: Option<&str>, files: I) -> Vec<Relation>
where
    I: IntoIterator<Item = &'a str>,
{
    let references = declared(globals);
    let found = uses(files, &references);
    references
        .into_iter()
        .map(|reference| {
            let mut fields: Vec<String> = Vec::new();
            let mut rules: Vec<String> = Vec::new();
            for u in found.iter().filter(|u| u.reference == reference.name) {
                if !fields.contains(&u.field) {
                    fields.push(u.field.clone());
                }
                if !rules.contains(&u.rule) {
                    rules.push(u.rule.clone());
                }
            }
            Relation {
                reference,
                fields,
                rules,
            }
        })
        .collect()
}

#[cfg(test)]
#[path = "relations_tests.rs"]
mod tests;

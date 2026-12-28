//! Tests only (feature `duckdb-examples`): each rule's examples as one
//! DuckDB query over its example records, run on an in-memory DuckDB, and
//! [`check_examples`] comparing what it gave with what each example
//! declares. Shipped builds lint without it (decision 0033, point 7).

use quality_rules_compile::{compile, FieldType, Schema};
use quality_rules_model::{parse, Position};
use quality_rules_sql::{quote_ident, Engine, Tables};

use crate::examples::{checked, literal, Expected, Record};
use crate::{globals, Code, Finding};

/// One rule's examples as a query: one row per example, in order, with the
/// rule's result. Bind the cut `cut_params` times.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExampleQuery {
    pub rule: String,
    pub at: Position,
    pub sql: String,
    pub cut_params: usize,
    /// Per row: what it declares, and its place among those of its kind.
    pub expected: Vec<(Expected, usize)>,
}

/// The examples of a rules file (with the table's global rules) as DuckDB
/// queries; a file that does not read, none.
pub fn example_queries(
    yaml: &str,
    schema: &Schema,
    global_rules: Option<&str>,
) -> Vec<ExampleQuery> {
    let Ok(file) = parse(yaml) else {
        return Vec::new();
    };
    let (file, ..) = globals::merge(file, global_rules);
    let (compiled, _) = compile(&file, schema);
    let (examples, _) = checked(&file, schema, &compiled);
    examples
        .iter()
        .filter_map(|e| {
            let (sql, cut_params) = query(e.rule, schema, &e.rows).ok()?;
            Some(ExampleQuery {
                rule: e.rule.id.clone(),
                at: e.at,
                sql,
                cut_params,
                expected: e.rows.iter().map(|(_, kind, i)| (*kind, *i)).collect(),
            })
        })
        .collect()
}

/// `SELECT <result> FROM (VALUES …) AS t("__row", <every field>)`.
fn query(
    c: &quality_rules_compile::Compiled,
    schema: &Schema,
    rows: &[(&Record, Expected, usize)],
) -> Result<(String, usize), String> {
    let rule =
        quality_rules_sql::rule(c, Engine::DuckDb, &Tables::new()).map_err(|e| format!("{e:?}"))?;
    let names: Vec<String> = schema
        .fields
        .keys()
        .map(|n| quote_ident(n).map_err(|e| format!("{e:?}")))
        .collect::<Result<_, _>>()?;
    let mut values = Vec::new();
    for (i, (record, ..)) in rows.iter().enumerate() {
        let cells: Vec<String> = schema
            .fields
            .iter()
            .map(|(name, t)| cell(*t, record.get(name).cloned().flatten()))
            .collect::<Result<_, _>>()?;
        values.push(format!("({i}, {})", cells.join(", ")));
    }
    let sql = format!(
        "SELECT {} FROM (VALUES {}) AS t(\"__row\", {}) ORDER BY \"__row\"",
        rule.text,
        values.join(", "),
        names.join(", ")
    );
    Ok((sql, rule.cut_params))
}

fn cell(t: FieldType, v: Option<quality_rules_model::Text>) -> Result<String, String> {
    let ty = match t {
        FieldType::Text | FieldType::Email => "VARCHAR",
        FieldType::Number => "DOUBLE",
        FieldType::Date => "DATE",
        FieldType::Boolean => "BOOLEAN",
    };
    let literal = match v {
        None => "NULL".to_string(),
        Some(v) => literal(t, &v)?,
    };
    Ok(format!("CAST({literal} AS {ty})"))
}

/// What the query gave against what each example declares.
pub fn check_examples(query: &ExampleQuery, results: &[Option<bool>]) -> Vec<Finding> {
    let got_key = |r: Option<bool>| match r {
        Some(true) => Expected::Fails.key(),
        Some(false) => Expected::Passes.key(),
        None => Expected::Skips.key(),
    };
    query
        .expected
        .iter()
        .zip(results.iter().copied().chain(std::iter::repeat(None)))
        .filter(|((kind, _), got)| kind.result() != *got)
        .map(|((kind, index), got)| {
            Finding::new(Code::Example, Some(&query.rule), Some(query.at))
                .with("expected_key", kind.key())
                .with("index", index.to_string())
                .with("got_key", got_key(got))
        })
        .collect()
}

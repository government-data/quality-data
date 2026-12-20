//! Whether a record is active (decision 0058, point 2), as the scratch
//! insert, the measures over the active records (decision 0104) and the
//! owners' directory read it: the `active` field's value, trimmed and in
//! upper case, among its `active_values`; written for Trino from the rule
//! language's tree.

use quality::mapping::{FieldRole, Mapping};
use quality_rules_sql::{Engine, Tables};
use quality_rules_tree::{Expr, Function, Literal};

use crate::Error;

fn call(function: Function, x: Expr) -> Expr {
    Expr::Call {
        function,
        args: vec![x],
    }
}

/// Whether a record is active, as SQL over its fields; `None` without an
/// `active` field, when every record counts.
pub fn active_records(mapping: &Mapping) -> Result<Option<String>, Error> {
    let Some((name, f)) = mapping
        .fields
        .iter()
        .find(|(_, f)| f.value.roles.contains(&FieldRole::Active))
    else {
        return Ok(None);
    };
    let e = Expr::InList {
        expr: Box::new(call(
            Function::Upper,
            call(Function::Trim, Expr::Field(name.clone())),
        )),
        list: f
            .value
            .active_values
            .iter()
            .map(|v| {
                let v = v.trim_matches([' ', '\u{a0}']).to_uppercase();
                Expr::Literal(Literal::Text(v))
            })
            .collect(),
        negated: false,
    };
    Ok(Some(
        quality_rules_sql::expr(&e, Engine::Trino, &Tables::new())?.text,
    ))
}

/// The scratch row's column `__act`: whether the record is active (every
/// record without an `active` field).
pub(crate) fn active_column(mapping: &Mapping) -> Result<String, Error> {
    let active = active_records(mapping)?.unwrap_or_else(|| "TRUE".into());
    Ok(format!("COALESCE({active}, FALSE) AS \"__act\""))
}

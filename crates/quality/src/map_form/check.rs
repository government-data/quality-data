//! A save's files checked as a draft's approval checks them (decision
//! 0111): the mapping must read, and no rules file may hold a lint error
//! against it.

use std::collections::BTreeMap;

use quality_rules::lint::Severity;
use quality_rules::model::GLOBAL_FILE;

use crate::mapping::Mapping;

/// Every error of `mapping` and `rules`, `file: CODE [rule]`; empty when
/// they hold.
pub fn errors(mapping: &str, rules: &BTreeMap<String, String>) -> Vec<String> {
    let parsed = match Mapping::parse(mapping) {
        Ok(m) => m,
        Err(e) => return vec![format!("mapping: {e:?}")],
    };
    let schema = parsed.schema();
    let globals = rules.get(GLOBAL_FILE).map(String::as_str);
    let mut out = Vec::new();
    for (file, yaml) in rules {
        let report = crate::rules_api::linted(yaml, &schema, Some(file), globals);
        for f in report
            .findings
            .iter()
            .filter(|f| f.severity() == Severity::Error)
        {
            let rule = f
                .rule
                .as_deref()
                .map(|r| format!(" {r}"))
                .unwrap_or_default();
            out.push(format!("{file}: {}{rule}", f.code.id()));
        }
    }
    out
}

//! The advisors' records to correct (decision 0098, the user's rulings of
//! 2026-12-08): per client record of a client dataset that fails a rule at
//! the cut, who the client is (its `document_type`, `document_number` and
//! `display_name` fields), the record's last update (its `updated` field),
//! the rules it fails and every mapped field's value at the cut, so the
//! advisor sees what to correct and the record as the source has it.
//!
//! Read from the cut's pinned silver, its record key hashed by the
//! findings key as the scratch rows' are, joined with the run's findings:
//! a record no finding names gets no row. A record without an advisor
//! counts under `''`, as the advisors' charts do. Personal data: Trino's
//! row filter gives these rows to the advisor whose code they carry (and
//! to their office supervisor and delegates) and to whoever may see the
//! dataset's personal data, no one else (`quality::advisor_grants`). Only
//! the newest cut keeps them: an evaluate deletes those of earlier cuts.

use quality::mapping::{FieldRole, Kind, Mapping};
use quality_rules_sql::quote_text;

use crate::findings::Findings;
use crate::gold::GOLD;
use crate::gold_advisors::advisor_field;
use crate::gold_charts::this_run;
use crate::gold_write::Run;
use crate::icd::{hashed, key, role, with_role, FINDINGS_KEY};
use crate::{quoted, Error, Statement};

/// The table's name.
pub const ADVISOR_RECORDS: &str = "chart_advisor_records";

/// A field's value as text: trimmed, empty as `NULL`; a whole number
/// without its decimals, another without trailing zeros; a date as ISO.
fn text(mapping: &Mapping, name: &str) -> Result<String, Error> {
    let q = quoted(name)?;
    let kind = mapping.fields.get(name).map(|f| f.value.kind);
    Ok(match kind {
        Some(Kind::Number) => format!(
            "CASE WHEN {q} IS NULL THEN NULL \
             WHEN {q} = round({q}) AND abs({q}) < 1e15 \
             THEN CAST(CAST({q} AS BIGINT) AS VARCHAR) \
             ELSE regexp_replace(format('%.6f', {q}), '0+$', '') END"
        ),
        _ => format!("NULLIF(trim(BOTH ' ' FROM CAST({q} AS VARCHAR)), '')"),
    })
}

fn one(mapping: &Mapping, r: FieldRole) -> Result<String, Error> {
    match role(mapping, r) {
        Some(name) => text(mapping, name),
        None => Ok("CAST(NULL AS VARCHAR)".into()),
    }
}

/// The holder's name: its `display_name` fields in the order the mapping
/// writes them, joined by a space; `NULL` with none or all empty.
fn display_name(mapping: &Mapping) -> Result<String, Error> {
    let mut names: Vec<(&String, u64)> = mapping
        .fields
        .iter()
        .filter(|(_, f)| f.value.roles.contains(&FieldRole::DisplayName))
        .map(|(n, f)| (n, f.at.line))
        .collect();
    names.sort_by(|a, b| (a.1, a.0).cmp(&(b.1, b.0)));
    Ok(match &names[..] {
        [] => "CAST(NULL AS VARCHAR)".to_string(),
        [(n, _)] => text(mapping, n)?,
        many => format!(
            "NULLIF(array_join(filter(ARRAY[{}], x -> x IS NOT NULL), ' '), '')",
            many.iter()
                .map(|(n, _)| text(mapping, n))
                .collect::<Result<Vec<_>, _>>()?
                .join(", ")
        ),
    })
}

/// Every mapped field's value as text, by its name.
fn values(mapping: &Mapping) -> Result<String, Error> {
    if mapping.fields.is_empty() {
        return Ok("CAST(MAP() AS MAP(VARCHAR, VARCHAR))".into());
    }
    let mut names = Vec::new();
    let mut texts = Vec::new();
    for name in mapping.fields.keys() {
        names.push(quote_text(name)?);
        texts.push(text(mapping, name)?);
    }
    Ok(format!(
        "MAP(CAST(ARRAY[{}] AS ARRAY(VARCHAR)), CAST(ARRAY[{}] AS ARRAY(VARCHAR)))",
        names.join(", "),
        texts.join(", ")
    ))
}

/// The record's last update: its `updated` field, a date; `NULL` without.
fn last_update(mapping: &Mapping) -> Result<String, Error> {
    Ok(match role(mapping, FieldRole::Updated) {
        Some(u) => format!("CAST({} AS DATE)", quoted(u)?),
        None => "CAST(NULL AS DATE)".into(),
    })
}

/// `chart_advisor_records`' rows over `silver` (the cut's pinned silver)
/// and the run's findings `current`: per failing record its advisor, its
/// keyed hash, document type and number, name, last update, the rules it
/// fails (the highest priority first) and their fields (the run's
/// `rule_results`), how many rules, their priority summed, the cut its
/// oldest finding opened at, and its fields' values. `None` on a dataset
/// without an advisor.
pub fn advisor_records(
    run: &Run<'_>,
    silver: &str,
    mapping: &Mapping,
    current: Findings<'_>,
) -> Result<Option<Statement>, Error> {
    let Some((advisor, _)) = advisor_field(mapping) else {
        return Ok(None);
    };
    let entity = with_role(mapping, FieldRole::Entity);
    let own: Vec<&String> = mapping.key.iter().collect();
    let record = if own.is_empty() { &entity } else { &own };
    Ok(Some(Statement {
        sql: format!(
            "WITH f AS (SELECT COALESCE(fg.grp, '') AS advisor, f.record, \
             array_agg(f.rule ORDER BY f.priority DESC, f.rule) AS rules, \
             COALESCE(array_distinct(array_agg(rr.field) FILTER (WHERE rr.field IS NOT NULL)), \
             CAST(ARRAY[] AS ARRAY(VARCHAR))) AS fields, \
             sum(f.priority) AS priority, min(f.since) AS since \
             FROM {findings} f JOIN {groups} fg ON fg.record = f.record \
             AND fg.dimension = {dimension} \
             LEFT JOIN (SELECT rule, field FROM {GOLD}.\"rule_results\" WHERE {this}) rr \
             ON rr.rule = f.rule GROUP BY 1, 2), \
             d AS (SELECT {hash} AS record, {doc_type} AS document_type, \
             {doc_number} AS document_number, {name} AS display_name, \
             {updated} AS last_update, {values} AS field_values \
             FROM (SELECT * FROM {silver}) s CROSS JOIN (SELECT \"key\" FROM {FINDINGS_KEY}) h), \
             r AS (SELECT record, arbitrary(document_type) AS document_type, \
             arbitrary(document_number) AS document_number, \
             arbitrary(display_name) AS display_name, arbitrary(last_update) AS last_update, \
             arbitrary(field_values) AS field_values FROM d \
             WHERE record IN (SELECT record FROM f) GROUP BY record) \
             SELECT f.advisor, f.record, r.document_type, r.document_number, r.display_name, \
             r.last_update, f.rules, f.fields, CAST(cardinality(f.rules) AS BIGINT), \
             CAST(f.priority AS DOUBLE), f.since, r.field_values \
             FROM f JOIN r ON r.record = f.record",
            findings = current.findings,
            groups = current.groups,
            this = this_run(run)?,
            dimension = quote_text(advisor)?,
            hash = hashed(&key(mapping, record)?),
            doc_type = one(mapping, FieldRole::DocumentType)?,
            doc_number = one(mapping, FieldRole::DocumentNumber)?,
            name = display_name(mapping)?,
            updated = last_update(mapping)?,
            values = values(mapping)?,
        ),
    }))
}

/// The rows of the dataset's cuts before the run's, which the newest cut's
/// replace: counted, then deleted.
pub fn earlier_records(run: &Run<'_>) -> Result<(Statement, Statement), Error> {
    let at = format!(
        "dataset = {} AND cut < {}",
        quote_text(run.dataset)?,
        run.cut.literal()
    );
    Ok((
        Statement {
            sql: format!("SELECT count(*) FROM {GOLD}.\"{ADVISOR_RECORDS}\" WHERE {at}"),
        },
        Statement {
            sql: format!("DELETE FROM {GOLD}.\"{ADVISOR_RECORDS}\" WHERE {at}"),
        },
    ))
}

#[cfg(test)]
#[path = "gold_advisor_records_tests.rs"]
mod tests;

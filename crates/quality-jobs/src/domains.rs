//! A `domains` job's bundle (decision 0097): the cut's distinct e-mail
//! domains of the values its `domain_resolves` rules check, read from the
//! cut's pinned silver (or bronze typed through the mapping, decision
//! 0061) as the job's own user; the job runner resolves each by DNS and
//! fills the outcome into the two writes that replace those domains' rows
//! in the checked domains' table. Domains checked with an answer within
//! `fresh_days` are not read again; a domain the resolver could not answer
//! for is written unknown and read again at the next cut.

use std::collections::BTreeMap;

use quality::bundle::{Bundle, Expect, PlaceholderType, MAX_DOMAINS};
use quality::mapping::{same_name, Mapping};
use quality_rules::check::Compiled;
use quality_rules::model::Pattern;
use quality_rules::sql::Tables;
use quality_rules_trino as trino;
use quality_rules_trino::{Cut, TablePath, DOMAIN_COLUMN};

use crate::evaluate::{pin, source_class};
use crate::steps::Steps;
use crate::{CompileError, Job};

/// What a domains job reads: the dataset's mapping and approved rules, the
/// tables their references read, its layers and the cut's accepted load.
#[derive(Debug, Clone)]
pub struct DomainsInput<'a> {
    pub mapping: &'a Mapping,
    pub rules: &'a [Compiled],
    pub tables: &'a Tables,
    /// `None` for a dataset read from bronze (decision 0061, point 2).
    pub silver: Option<TablePath>,
    pub bronze: TablePath,
    pub load: Option<&'a str>,
    /// An incremental cut's window across its loads (decision 0109).
    pub across: Option<crate::Window<'a>>,
    /// Bronze's column types, for a dataset read from bronze.
    pub bronze_types: &'a BTreeMap<String, String>,
    /// How long a domain checked with an answer is not checked again.
    pub fresh_days: u32,
}

/// The placeholders the cut's pins fill.
const SILVER_PIN: &str = "silver_snapshot";
const BRONZE_PIN: &str = "bronze_snapshot";
/// The domains read and the placeholder its outcome fills.
const READ: &str = "domains";
const OUTCOME: &str = "checked";

/// Whether some rule checks an e-mail domain: the cut chain runs a
/// `domains` job before its evaluate only then.
pub fn checks_domains(rules: &[Compiled]) -> bool {
    rules.iter().any(|r| r.pattern == Pattern::DomainResolves)
}

/// The domains job's bundle: the cut pinned, its domains read, then their
/// earlier rows removed and their outcome written.
pub fn domains(job: &Job<'_>, input: &DomainsInput<'_>) -> Result<Bundle, CompileError> {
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
    let checked: Vec<&Compiled> = input
        .rules
        .iter()
        .filter(|r| r.pattern == Pattern::DomainResolves)
        .collect();
    let read = trino::distinct_domains(
        &format!("{relation} s"),
        &checked,
        input.tables,
        &cut,
        (input.fresh_days, MAX_DOMAINS),
    )?;
    // Rules changed since the chain was planned: the pin alone, harmless.
    let Some(read) = read else {
        return Ok(job.bundle(steps));
    };
    let expects = Expect::Domains {
        max_rows: MAX_DOMAINS,
    };
    steps.job_read(READ.into(), read, expects);
    steps.placeholder(OUTCOME, PlaceholderType::Domains, READ, DOMAIN_COLUMN);
    steps.delete("earlier_checked".into(), trino::delete_checked(OUTCOME)?);
    steps.insert(OUTCOME.into(), trino::insert_checked(OUTCOME)?);
    Ok(job.bundle(steps))
}

#[cfg(test)]
mod tests {
    use super::*;
    use quality::bundle::RunAs;

    fn path(ns: &str) -> TablePath {
        TablePath {
            catalog: "lake".into(),
            namespace: ns.into(),
            table: "clients".into(),
        }
    }

    fn rules(yaml: &str, mapping: &Mapping) -> Vec<Compiled> {
        let file = quality_rules::model::parse(yaml).unwrap();
        let (compiled, problems) = quality_rules::check::compile(&file, &mapping.schema());
        assert!(problems.is_empty(), "{problems:?}");
        compiled
    }

    fn job() -> Job<'static> {
        Job {
            run: "0b9c6a1e-0000-4000-8000-0000000000d7",
            kind: "domains",
            dataset: Some("clients"),
            cut: Some("2026-10-31"),
            attempt: 1,
            run_seq: None,
            catalog_commit: Some("c0ffee"),
        }
    }

    #[test]
    fn a_domains_job_reads_the_cuts_domains_then_replaces_their_outcome() {
        let mapping = Mapping::parse(
            "dataset: clients\nsource: clients\nfields:\n  \
             Email: { column: email, type: text }\n  Name: { column: name, type: text }\n",
        )
        .unwrap();
        let compiled = rules(
            "dataset: clients\nrules:\n  - { id: E, field: Email, check: domain_resolves }\n  \
             - { id: N, field: Name, check: required }\n",
            &mapping,
        );
        assert!(checks_domains(&compiled));
        let types = BTreeMap::new();
        let input = DomainsInput {
            mapping: &mapping,
            rules: &compiled,
            tables: &Tables::new(),
            silver: Some(path("clients_silver")),
            bronze: path("clients_bronze"),
            load: Some("0b9c6a1e-0000-4000-8000-000000000005"),
            across: None,
            bronze_types: &types,
            fresh_days: 7,
        };
        let b = domains(&job(), &input).unwrap();
        assert!(b.well_formed(), "{b:?}");
        let ids: Vec<&str> = b.statements.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(
            ids,
            ["silver_snapshot", "domains", "earlier_checked", "checked"]
        );
        let read = &b.statements[1];
        assert_eq!(read.run_as, RunAs::Job);
        assert_eq!(
            read.expects,
            Expect::Domains {
                max_rows: MAX_DOMAINS
            }
        );
        assert!(read
            .sql
            .contains("regexp_extract(CAST(\"Email\" AS VARCHAR)"));
        assert!(!read.sql.contains("\"Name\""));
        assert!(read.sql.contains("FOR VERSION AS OF {{silver_snapshot}}"));
        assert!(read.sql.contains("INTERVAL '7' DAY"));
        // One row per domain, even for a single checked field.
        assert!(read.sql.starts_with("SELECT DISTINCT "));
        let lock = Some("lake_qd_lake.quality_ref.email_domains".to_string());
        for w in &b.statements[2..] {
            assert!(w.sql.contains("{{checked}}"));
            assert_eq!(w.lock, lock);
        }
        assert_eq!(b.placeholders.len(), 2);
        assert_eq!(b.placeholders[1].ty, PlaceholderType::Domains);
    }

    #[test]
    fn without_a_domain_rule_only_the_cut_is_pinned() {
        let mapping = Mapping::parse(
            "dataset: clients\nsource: clients\nfields:\n  Name: { column: name, type: text }\n",
        )
        .unwrap();
        let compiled = rules(
            "dataset: clients\nrules:\n  - { id: N, field: Name, check: required }\n",
            &mapping,
        );
        assert!(!checks_domains(&compiled));
        let types = BTreeMap::new();
        let input = DomainsInput {
            mapping: &mapping,
            rules: &compiled,
            tables: &Tables::new(),
            silver: Some(path("clients_silver")),
            bronze: path("clients_bronze"),
            load: None,
            across: None,
            bronze_types: &types,
            fresh_days: 7,
        };
        let b = domains(&job(), &input).unwrap();
        assert!(b.well_formed());
        assert_eq!(b.statements.len(), 1);
        assert_eq!(
            domains(&Job { cut: None, ..job() }, &input),
            Err(CompileError::Incomplete("cut"))
        );
    }
}

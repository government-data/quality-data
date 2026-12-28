//! The statements of a quality job on Trino 484 (decision 0090, step 10):
//! the core writes every statement a job runner submits, from the same
//! tree DuckDB's SQL comes from (`quality-rules-sql`, `Engine::Trino`).
//! Pure: it takes a mapping, compiled rules and table paths and returns
//! SQL text, never a connection. Every read is pinned to a snapshot
//! (`FOR VERSION AS OF`); the cut is a checked `DATE` literal ([`Cut`],
//! ruling 52), so every statement is complete with nothing bound.

mod active;
mod changes;
mod distribution;
mod domains;
mod extract;
mod field_quality;
mod files;
mod findings;
mod fingerprint;
mod gold;
mod gold_campaigns;
mod gold_chart_tables;
mod gold_charts;
mod gold_charts_domains;
mod gold_charts_entities;
mod gold_charts_groups;
mod gold_charts_rules;
mod gold_dashboards;
mod gold_distribution;
mod gold_findings;
mod gold_owner_records;
mod gold_owners;
mod gold_requeue;
mod gold_scratch;
mod gold_secrets;
mod gold_summary;
mod gold_tables;
mod gold_views;
mod gold_write;
mod icd;
mod job_counts;
mod layer_catalogs;
mod loads;
mod maintain;
mod measures;
mod owner_directory;
mod profile;
mod read;
mod retract;
mod rules;
mod samples;
mod scratch;
mod values;

pub use active::active_records;
pub use changes::{
    advance_slot, counter_version, extract_changes, extract_counted, pg_fingerprints, slot_name,
    source_version, ChangeLog, Changes, Counted, Counter, SourceColumn, SOURCE_VERSION_COLUMNS,
};
pub use distribution::{outliers, variable_percentiles, Method};
pub use domains::{
    checked_value, delete_checked, distinct_domains, domains_install, insert_checked, DOMAIN_COLUMN,
};
pub use extract::{
    bronze_type, create_bronze, create_catalog, drop_catalog, extract, extract_split, key_range,
    source_databases, source_engine, source_listing, split, Connector, Conversion, Range, Source,
    SourceWindow, SYSTEM_TABLES,
};
pub use field_quality::{field_quality, field_quality_parts, FieldSources, FIELDS_PER_STATEMENT};
pub use files::{
    create_files_catalog, create_rejects, extract_files, files_part, insert_rejects,
    mapped_columns, prepare_rejects, rejects_add_column, FilesPart, PROVENANCE_COLUMNS, REJECTS,
    REJECT_COLUMNS,
};
pub use findings::{
    finding_groups, findings, findings_parts, queues, Findings, FINDINGS_TERMS_PER_STATEMENT,
};
pub use fingerprint::{source_fingerprints, FINGERPRINT_COLUMNS};
pub use gold::{
    install, install_current_run, install_gold_tables, install_shared, install_views, GoldTable,
    DETAILS, GOLD, REMEDIATION_SLAS, RUN_SUMMARY,
};
pub use gold_campaigns::{
    campaign_progress, campaign_progress_read, campaign_rows, delete_campaign, CampaignScope,
};
pub use gold_charts::{
    dataset_charts, dimensions_by_cut, dimensions_by_field, meets, DOMAIN_RESOLVES, MEASURES,
    TREND_CUTS,
};
pub use gold_charts_domains::{email_domains_chart, EMAIL_DOMAINS_FEWEST};
pub use gold_charts_entities::{
    band_transitions, bands_by_segment, icd_distribution, profiling, update_recency,
};
pub use gold_charts_groups::{
    groups_changed, groups_p_chart, largest_groups, outliers_by_group, psi_by_decile,
    remediation_queues, sfc_view, TOP_GROUPS,
};
pub use gold_charts_rules::{
    conformity_by_rule, failures_by_dimension, failures_by_field, lowest_icd, trend_by_cut,
};
pub use gold_dashboards::{
    dataset_dashboard_rows, delete_dataset_dashboard, insert_dataset_dashboard, DATASET_DASHBOARDS,
};
pub use gold_distribution::{outlier_rows, percentile_guard, percentile_row};
pub use gold_findings::{previous_findings, run_findings, GoldFindings};
pub use gold_owner_records::{earlier_records, owner_records, OWNER_RECORDS};
pub use gold_owners::{
    owner_field, owner_fields, owner_groups, owner_labels, owner_score, owner_timeline,
    OwnerFindings,
};
pub use gold_requeue::{delete_superseded_queues, requeue, superseded_queues};
pub use gold_scratch::{entity_icd, group_metrics};
pub use gold_secrets::findings_key_insert;
pub use gold_summary::{started_ms, summary, Summary};
pub use gold_write::{delete_older, delete_run, flip, insert, older_rows, run_read, run_rows, Run};
pub use icd::{
    key as entity_key, key_duplicates, measured, scratch_insert, IcdRule, Measured, FINDINGS_KEY,
    KEY_CHECK_COLUMNS, SCRATCH,
};
pub use job_counts::{
    count_into, count_read, delete_run_counts, rule_test_counts, run_count_rows, run_counts,
    COUNT_COLUMN, JOB_COUNTS,
};
pub use layer_catalogs::{layer_catalogs, layer_key_names};
pub use loads::{
    accepted, accepted_in, create_schema, create_silver, delete_load, derive_silver,
    derive_silver_from, derive_silver_with, load_count, load_rows, loads_of_cut, migrate_to_loads,
    not_derived_count, prepare, table_columns, Accepted, Across, FilePiece, Piece, DELETED, LOAD,
};
pub use maintain::{
    count_load, count_scratch, delete_scratch, optimize_cut, optimize_gold, FILE_SIZE_THRESHOLD,
    MAINT_CATALOG, OPTIMIZE_COLUMNS,
};
pub use measures::{dimension_values, MEASURES_PER_STATEMENT, REPEATS_PER_STATEMENT};
pub use owner_directory::{owner_directory, DIRECTORY_COLUMNS, DIRECTORY_PAGE, DIRECTORY_PAGES};
pub use profile::{
    bronze_profile, field_profile, recency, shape_of, RECENCY_BANDS, RECENCY_DAYS, SHAPE_LEN,
};
pub use quality_rules_sql::{Cut, ShapeKind};
pub use read::{current_snapshot, pinned, pinned_by, typed_select, Pinned, TablePath};
pub use retract::{
    dataset_rows, delete_dataset, delete_older_slas, delete_run_slas, insert_slas, older_slas,
    run_slas, tombstone, Sla,
};
pub use rules::{rule_counts, rule_results, rule_results_parts, RULE_RESULTS_PER_STATEMENT};
pub use samples::{rule_samples, sample_column, sample_rows, shown_fields, SAMPLE_HEAD};
pub use scratch::{entities, groups, means, scratch_delete, scratch_rows};
pub use values::{entity_lookup, profile_column, source_page, source_profile, PROFILE_PER_COLUMN};

use quality_rules_sql::quote_ident;

/// One statement, complete: nothing is bound to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Statement {
    pub sql: String,
}

/// What cannot be written safely, or a rule that does not compile to SQL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Sql(quality_rules_sql::Error),
    /// A rule's SQL could not be written: its id and why.
    Rule(String, quality_rules_sql::Error),
    /// A field the mapping does not have.
    UnknownField(String),
    /// A placeholder name a job runner would not take (`[a-z0-9_]`).
    BadPlaceholder(String),
}

impl From<quality_rules_sql::Error> for Error {
    fn from(e: quality_rules_sql::Error) -> Self {
        Self::Sql(e)
    }
}

fn quoted(name: &str) -> Result<String, Error> {
    Ok(quote_ident(name)?)
}

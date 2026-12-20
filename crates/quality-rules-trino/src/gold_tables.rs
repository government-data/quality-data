//! Gold's tables (decision 0090, point 3): `run_summary`, the detail
//! tables and `remediation_slas`, each with its own columns after
//! `dataset`, `cut` and `run_id`; gold.rs makes them at the install.

use crate::gold_chart_tables as c;

/// A gold table: its name and its own columns, after `dataset`, `cut` and
/// `run_id`.
#[derive(Debug, Clone, Copy)]
pub struct GoldTable {
    pub name: &'static str,
    pub columns: &'static [(&'static str, &'static str)],
}

const BIGINT: &str = "BIGINT";
const DOUBLE: &str = "DOUBLE";
const TEXT: &str = "VARCHAR";

/// `run_summary`: the flip of point 4 is one row of it.
pub const RUN_SUMMARY: GoldTable = GoldTable {
    name: "run_summary",
    columns: &[
        ("run_seq", BIGINT),
        ("job_id", TEXT),
        ("records", BIGINT),
        ("duration_ms", BIGINT),
        ("rules_commit", TEXT),
        ("reported_at", "TIMESTAMP(6) WITH TIME ZONE"),
        ("igcd", DOUBLE),
        ("entities", BIGINT),
        ("band_high", BIGINT),
        ("band_medium", BIGINT),
        ("band_low", BIGINT),
    ],
};

/// The detail tables, as the PostgreSQL index stores them (decision 0089,
/// point 2.1), plus `findings` and `finding_groups` (decision 0059) and
/// `entity_icd`; not `job_stats`, whose stage timings are metrics (decision
/// 0090, ruling 70).
pub const DETAILS: &[GoldTable] = &[
    GoldTable {
        name: "rule_results",
        columns: &[
            ("rule", TEXT),
            ("applies", BIGINT),
            ("failures", BIGINT),
            ("field", TEXT),
            ("pattern", TEXT),
            ("dimension", TEXT),
            ("severity", TEXT),
        ],
    },
    // The quality dimensions per field (decision 0095): counts and sums
    // only, so each value can be checked by hand; over every record of the
    // measure's population, then over its active ones.
    GoldTable {
        name: "dimension_values",
        columns: &[
            ("field", TEXT),
            ("dimension", TEXT),
            ("kind", TEXT),
            ("n", BIGINT),
            ("hits", BIGINT),
            ("hits_2", BIGINT),
            ("sum_a", DOUBLE),
            ("sum_b", DOUBLE),
            ("value", DOUBLE),
            ("lower_better", "BOOLEAN"),
            // The same over the active records (decision 0104).
            ("n_active", BIGINT),
            ("hits_active", BIGINT),
            ("hits_2_active", BIGINT),
            ("sum_a_active", DOUBLE),
            ("sum_b_active", DOUBLE),
            ("value_active", DOUBLE),
        ],
    },
    GoldTable {
        name: "field_quality",
        columns: &[
            ("field", TEXT),
            ("empty", BIGINT),
            ("distinct_values", BIGINT),
            ("pattern", TEXT),
            ("pattern_count", BIGINT),
            ("floating", "BOOLEAN"),
            ("mean_icd", DOUBLE),
            ("recency", "ARRAY(BIGINT)"),
        ],
    },
    GoldTable {
        name: "group_metrics",
        columns: &[
            ("dimension", TEXT),
            ("grp", TEXT),
            ("records", BIGINT),
            ("serious", BIGINT),
            ("mean_icd", DOUBLE),
        ],
    },
    GoldTable {
        name: "distribution_checks",
        columns: &[
            ("variable", TEXT),
            ("dimension", TEXT),
            ("grp", TEXT),
            ("percentiles", "ARRAY(DOUBLE)"),
            ("records", BIGINT),
            ("low", BIGINT),
            ("high", BIGINT),
        ],
    },
    GoldTable {
        name: "cells",
        columns: &[
            ("cell", TEXT),
            ("ok", BIGINT),
            ("total", BIGINT),
            ("passes", "BOOLEAN"),
            ("missing", BIGINT),
            ("margin", BIGINT),
        ],
    },
    GoldTable {
        name: "queue_findings",
        columns: &[
            ("dimension", TEXT),
            ("grp", TEXT),
            ("since", "DATE"),
            ("open", BIGINT),
            ("resolved", BIGINT),
            ("priority", DOUBLE),
        ],
    },
    GoldTable {
        name: "findings",
        columns: &[
            ("record", TEXT),
            ("rule", TEXT),
            ("priority", DOUBLE),
            ("since", "DATE"),
        ],
    },
    GoldTable {
        name: "finding_groups",
        columns: &[("record", TEXT), ("dimension", TEXT), ("grp", TEXT)],
    },
    // The chart tables (decision 0090, point 3.3): each chart's rows for
    // the cut, and which charts the dataset meets.
    GoldTable {
        name: "dataset_charts",
        columns: &[
            ("chart", TEXT),
            ("met", "BOOLEAN"),
            ("needs", "ARRAY(VARCHAR)"),
        ],
    },
    GoldTable {
        name: "chart_dimensions_by_field",
        columns: &[
            ("field", TEXT),
            ("dimension", TEXT),
            ("kind", TEXT),
            ("n", BIGINT),
            ("hits", BIGINT),
            ("hits_2", BIGINT),
            ("sum_a", DOUBLE),
            ("sum_b", DOUBLE),
            ("value", DOUBLE),
            ("lower_better", "BOOLEAN"),
        ],
    },
    GoldTable {
        name: "chart_dimensions_by_cut",
        columns: &[
            ("for_cut", "DATE"),
            ("dimension", TEXT),
            ("fields", BIGINT),
            ("value", DOUBLE),
            ("lower_better", "BOOLEAN"),
        ],
    },
    // The rule charts (decision 0031's catalog; the guide's sections 3 to
    // 7): their PostgreSQL forms' columns, the cut of a trend's point as
    // `for_cut`.
    GoldTable {
        name: "chart_trend_by_cut",
        columns: &[
            ("for_cut", "DATE"),
            ("records", BIGINT),
            ("failures", BIGINT),
            ("conformity", DOUBLE),
            ("igcd", DOUBLE),
        ],
    },
    GoldTable {
        name: "chart_conformity_by_rule",
        columns: &[
            ("rule", TEXT),
            ("field", TEXT),
            ("dimension", TEXT),
            ("severity", TEXT),
            ("applies", BIGINT),
            ("failures", BIGINT),
            ("conformity", DOUBLE),
            ("rule_text", TEXT),
        ],
    },
    GoldTable {
        name: "chart_failures_by_dimension",
        columns: &[
            ("dimension", TEXT),
            ("severity", TEXT),
            ("rules", BIGINT),
            ("applies", BIGINT),
            ("failures", BIGINT),
        ],
    },
    GoldTable {
        name: "chart_failures_by_field",
        columns: &[
            ("field", TEXT),
            ("rules", BIGINT),
            ("applies", BIGINT),
            ("failures", BIGINT),
        ],
    },
    GoldTable {
        name: "chart_lowest_icd",
        columns: &[("field", TEXT), ("icd", DOUBLE)],
    },
    // The entity, recency and profiling charts (the guide's sections 8 to
    // 11 and 18): entities as counts only.
    GoldTable {
        name: "chart_icd_distribution",
        columns: &[("from_icd", DOUBLE), ("entities", BIGINT)],
    },
    GoldTable {
        name: "chart_bands_by_segment",
        columns: &[
            ("segment", TEXT),
            ("high", BIGINT),
            ("medium", BIGINT),
            ("low", BIGINT),
            ("entities", BIGINT),
        ],
    },
    GoldTable {
        name: "chart_band_transitions",
        columns: &[("from_band", TEXT), ("to_band", TEXT), ("entities", BIGINT)],
    },
    GoldTable {
        name: "chart_update_recency",
        columns: &[("band", TEXT), ("records", BIGINT), ("position", BIGINT)],
    },
    GoldTable {
        name: "chart_profiling",
        columns: &[
            ("field", TEXT),
            ("records", BIGINT),
            ("empty", BIGINT),
            ("empty_share", DOUBLE),
            ("distinct_values", BIGINT),
            ("pattern", TEXT),
            ("floating", "BOOLEAN"),
            ("pattern_share", DOUBLE),
        ],
    },
    // The SFC, groups, distribution and queues charts (their columns in
    // gold_chart_tables.rs).
    c::SFC_VIEW,
    c::GROUPS_P_CHART,
    c::LARGEST_GROUPS,
    c::GROUPS_CHANGED,
    c::OUTLIERS_BY_GROUP,
    c::PSI_BY_DECILE,
    c::REMEDIATION_QUEUES,
    c::EMAIL_DOMAINS,
    // The owners' charts (decision 0098, point 3): per owner of a
    // client dataset, and the owners' groups from the owners' own.
    GoldTable {
        name: "chart_owner_score",
        columns: &[
            ("owner", TEXT),
            ("clients", BIGINT),
            ("failures", BIGINT),
            ("icd", DOUBLE),
            ("score", DOUBLE),
            ("band", TEXT),
            ("open", BIGINT),
            ("new", BIGINT),
            ("closed", BIGINT),
            ("overdue", BIGINT),
            ("open_before", BIGINT),
            ("closure_rate", DOUBLE),
        ],
    },
    GoldTable {
        name: "chart_owner_fields",
        columns: &[
            ("owner", TEXT),
            ("field", TEXT),
            ("rule", TEXT),
            ("dimension", TEXT),
            ("severity", TEXT),
            ("failures", BIGINT),
            ("open", BIGINT),
            ("new", BIGINT),
            ("priority", DOUBLE),
            ("rule_text", TEXT),
        ],
    },
    GoldTable {
        name: "chart_owner_timeline",
        columns: &[
            ("owner", TEXT),
            ("for_cut", "DATE"),
            ("clients", BIGINT),
            ("icd", DOUBLE),
            ("opened", BIGINT),
            ("closed", BIGINT),
            ("open", BIGINT),
            ("open_before", BIGINT),
        ],
    },
    GoldTable {
        name: "chart_owner_groups",
        columns: &[("owner", TEXT), ("group_code", TEXT), ("name", TEXT)],
    },
    // The entity's words for its owners, groups and records, per language
    // (decision 0112, point 3), written by the evaluate of the owners'
    // directory: the owners' dashboard names them so.
    GoldTable {
        name: "owner_labels",
        columns: &[("locale", TEXT), ("word", TEXT), ("value", TEXT)],
    },
    // Each client record failing a rule, with who the client is and its
    // fields' values (decision 0098, the rulings of 2026-12-08): personal
    // data, read only by the record's owner and whoever may see the
    // dataset's personal data; the newest cut only.
    GoldTable {
        name: "chart_owner_records",
        columns: &[
            ("owner", TEXT),
            ("record", TEXT),
            ("document_type", TEXT),
            ("document_number", TEXT),
            ("display_name", TEXT),
            ("last_update", "DATE"),
            ("rules", "ARRAY(VARCHAR)"),
            ("fields", "ARRAY(VARCHAR)"),
            ("failures", BIGINT),
            ("priority", DOUBLE),
            ("since", "DATE"),
            ("field_values", "MAP(VARCHAR, VARCHAR)"),
        ],
    },
    // Each campaign's progress per owner (decision 0098, point 8).
    GoldTable {
        name: "chart_campaign_progress",
        columns: &[
            ("campaign", TEXT),
            ("campaign_name", TEXT),
            ("owner", TEXT),
            ("goal", TEXT),
            ("target", DOUBLE),
            ("baseline_cut", "DATE"),
            ("clients", BIGINT),
            ("icd", DOUBLE),
            ("open_at_start", BIGINT),
            ("closed", BIGINT),
            ("open", BIGINT),
            ("overdue", BIGINT),
        ],
    },
    // One row per entity (ruled by the user 2026-11-25, closing decision
    // 0089's Open 2): its keyed hash, never its key, so the bands of two
    // cuts can be matched (`band_transitions`).
    GoldTable {
        name: "entity_icd",
        columns: &[
            ("entity", TEXT),
            ("icd", DOUBLE),
            ("band", TEXT),
            ("segment", TEXT),
        ],
    },
];

/// `remediation_slas`: a dataset's SLAs by queue, no cut (ruled by the
/// user 2026-11-25, an exception to point 3.2); a `slas` job replaces them.
pub const REMEDIATION_SLAS: GoldTable = GoldTable {
    name: "remediation_slas",
    columns: &[
        ("dimension", TEXT),
        ("grp", TEXT),
        ("days", "INTEGER"),
        ("updated_at", "TIMESTAMP(6) WITH TIME ZONE"),
    ],
};

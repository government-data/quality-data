//! Gold, the system of record of the results (decision 0090, points 3 and
//! 4): its tables in `quality_gold`, made once at the module's install by
//! its own user (jobs never create a table), the views people read, the
//! scratch table and the findings key's table. Every detail table carries
//! `dataset`, `cut` and `run_id` and is partitioned by them; `run_summary`
//! by `dataset`, with `run_seq`.

use crate::Statement;
use quality::layers_bucket::Catalogs;

pub use crate::gold_tables::{GoldTable, DETAILS, REMEDIATION_SLAS, RUN_SUMMARY};

/// Columns added to a table after it was first made: the install adds
/// each where it is missing (migrations only add).
pub(crate) const ADDED_COLUMNS: &[(&str, &str)] = &[
    ("chart_conformity_by_rule", "rule_text"),
    ("chart_remediation_queues", "slas_seq"),
    ("dimension_values", "n_active"),
    ("dimension_values", "hits_active"),
    ("dimension_values", "hits_2_active"),
    ("dimension_values", "sum_a_active"),
    ("dimension_values", "sum_b_active"),
    ("dimension_values", "value_active"),
    ("chart_sfc_view", "field"),
    ("chart_sfc_view", "dimension"),
    ("chart_sfc_view", "kind"),
    ("chart_sfc_view", "n"),
    ("chart_sfc_view", "correct"),
    ("chart_sfc_view", "value"),
    ("chart_sfc_view", "distance"),
    ("chart_sfc_view", "cells"),
    ("chart_sfc_view", "passing"),
    ("chart_sfc_view", "indicator"),
    ("chart_sfc_view", "band"),
    ("chart_owner_groups", "name"),
];

/// Tables renamed in place (decision 0112, ruling 4: the advisors became
/// owners), before the tables are made: once renamed the old name is gone,
/// so it can run twice. Never dropped: the history stays.
pub(crate) const RENAMED_TABLES: &[(&str, &str)] = &[
    ("chart_advisor_score", "chart_owner_score"),
    ("chart_advisor_fields", "chart_owner_fields"),
    ("chart_advisor_timeline", "chart_owner_timeline"),
    ("chart_advisor_offices", "chart_owner_groups"),
    ("chart_advisor_records", "chart_owner_records"),
];

/// Columns renamed in place, on the tables' new names (decision 0112).
pub(crate) const RENAMED_COLUMNS: &[(&str, &str, &str)] = &[
    ("chart_owner_score", "advisor", "owner"),
    ("chart_owner_fields", "advisor", "owner"),
    ("chart_owner_timeline", "advisor", "owner"),
    ("chart_owner_groups", "advisor", "owner"),
    ("chart_owner_groups", "office", "group_code"),
    ("chart_owner_records", "advisor", "owner"),
    ("chart_campaign_progress", "advisor", "owner"),
];

/// Views of an earlier version no table backs any more (decision 0112,
/// ruling 4): the only `DROP` the install says, by name, never a table.
pub(crate) const RETIRED_VIEWS: &[&str] = &[
    "v_chart_advisor_score",
    "v_chart_advisor_fields",
    "v_chart_advisor_timeline",
    "v_chart_advisor_offices",
    "v_chart_advisor_records",
    "v_advisor_office",
];

/// The schema gold's tables live in, in the lake catalog.
pub const GOLD: &str = "\"lake\".\"quality_gold\"";

fn create(t: &GoldTable, partitioning: &str) -> String {
    let mut cols = vec![
        "dataset VARCHAR".to_string(),
        "cut DATE".to_string(),
        "run_id VARCHAR".to_string(),
    ];
    cols.extend(t.columns.iter().map(|(n, ty)| format!("\"{n}\" {ty}")));
    format!(
        "CREATE TABLE IF NOT EXISTS {GOLD}.\"{}\" ({}) WITH (partitioning = ARRAY[{partitioning}])",
        t.name,
        cols.join(", ")
    )
}

fn plain(sql: String) -> Statement {
    Statement { sql }
}

/// The install's statements for one bucket, in order: gold's schema and
/// tables, the jobs' counts (ruling 53), the views people read, then the
/// shared schemas (the scratch table, the findings key's table, the checked
/// domains). Written against the neutral catalogs (`lake`, `gold`), which
/// the job compiler moves to a bucket's.
/// Each can run twice. The views join with `ON`, never `USING` with `t.*`
/// (T2: `t.*` after `USING` drops the join columns, and a row filter on
/// `dataset` then fails).
pub fn install() -> Vec<Statement> {
    let mut out = install_gold_tables();
    out.extend(install_current_run(&[]));
    out.extend(install_views(&[]));
    out.extend(install_shared());
    out
}

/// The shared schemas, `qd-lake`'s only whatever a dataset's bucket: the
/// evaluations' scratch, the findings key, the checked e-mail domains.
pub fn install_shared() -> Vec<Statement> {
    let mut out = vec![
        plain("CREATE SCHEMA IF NOT EXISTS \"lake\".\"quality_scratch\"".into()),
        plain("CREATE SCHEMA IF NOT EXISTS \"lake\".\"quality_secrets\"".into()),
    ];
    out.push(plain(format!(
        "CREATE TABLE IF NOT EXISTS {} (job_id VARCHAR, dataset VARCHAR, k VARCHAR, \
         r_key VARCHAR, s VARCHAR, a DOUBLE, serious BOOLEAN, act BOOLEAN, icd DOUBLE, \
         r ARRAY(BOOLEAN), f ARRAY(DOUBLE), g ARRAY(VARCHAR), c ARRAY(BOOLEAN)) \
         WITH (partitioning = ARRAY['job_id'])",
        crate::SCRATCH
    )));
    out.push(plain(format!(
        "CREATE TABLE IF NOT EXISTS {} (\"key\" VARBINARY)",
        crate::FINDINGS_KEY
    )));
    // The checked e-mail domains (decision 0097): fixed names, never fail.
    out.extend(crate::domains_install().unwrap_or_default());
    out
}

/// Gold's own schema and tables, written against the neutral catalogs:
/// what every bucket's install runs, moved to that bucket's catalogs
/// (decision 0114, layers per bucket), before any bucket's views.
pub fn install_gold_tables() -> Vec<Statement> {
    let mut out = vec![plain(format!("CREATE SCHEMA IF NOT EXISTS {GOLD}"))];
    out.extend(
        RETIRED_VIEWS
            .iter()
            .map(|v| plain(format!("DROP VIEW IF EXISTS {GOLD}.\"{v}\""))),
    );
    out.extend(RENAMED_TABLES.iter().map(|(old, new)| {
        plain(format!(
            "ALTER TABLE IF EXISTS {GOLD}.\"{old}\" RENAME TO {GOLD}.\"{new}\""
        ))
    }));
    out.extend(RENAMED_COLUMNS.iter().map(|(table, old, new)| {
        plain(format!(
            "ALTER TABLE IF EXISTS {GOLD}.\"{table}\" RENAME COLUMN IF EXISTS \"{old}\" TO \"{new}\""
        ))
    }));
    out.push(plain(create(&RUN_SUMMARY, "'dataset'")));
    out.extend(
        DETAILS
            .iter()
            .map(|t| plain(create(t, "'dataset', 'cut', 'run_id'"))),
    );
    let mut slas = vec!["dataset VARCHAR".to_string(), "run_id VARCHAR".to_string()];
    slas.extend(
        REMEDIATION_SLAS
            .columns
            .iter()
            .map(|(n, ty)| format!("\"{n}\" {ty}")),
    );
    out.push(plain(format!(
        "CREATE TABLE IF NOT EXISTS {GOLD}.\"remediation_slas\" ({}) \
         WITH (partitioning = ARRAY['dataset', 'run_id'])",
        slas.join(", ")
    )));
    for (table, column) in ADDED_COLUMNS {
        let ty = DETAILS
            .iter()
            .find(|t| t.name == *table)
            .and_then(|t| t.columns.iter().find(|(n, _)| n == column))
            .map(|(_, ty)| *ty)
            .expect("an added column of a gold table");
        out.push(plain(format!(
            "ALTER TABLE {GOLD}.\"{table}\" ADD COLUMN IF NOT EXISTS \"{column}\" {ty}"
        )));
    }
    out.push(crate::gold_dashboards::install_table());
    out.push(crate::job_counts::create());
    out
}

/// Each bucket's `current_run` view, reading every bucket in `all` (none,
/// or one: its own only): made on every bucket before any other view,
/// which joins it.
pub fn install_current_run(all: &[Catalogs]) -> Vec<Statement> {
    vec![crate::gold_views::current_run_view(all)]
}

/// The views people read over gold, each reading every bucket in `all`
/// (decision 0114, layers per bucket; core decision 0112's amendment:
/// every bucket's views list every bucket's rows), whichever bucket's
/// catalog they are read through. Written against the neutral catalogs
/// for their own bucket; the other buckets' parts named.
pub fn install_views(all: &[Catalogs]) -> Vec<Statement> {
    let mut out = crate::gold_views::current_views(all);
    out.extend(crate::gold_views::entity_views());
    out.push(crate::gold_views::owner_group_view());
    out.push(crate::gold_dashboards::install_view(all));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gold_is_partitioned_as_point_3_says_and_read_through_views() {
        let all = install();
        let sql: Vec<&str> = all.iter().map(|s| s.sql.as_str()).collect();
        let summary = sql
            .iter()
            .find(|s| s.contains("\"run_summary\" ("))
            .unwrap();
        assert!(summary.contains("\"run_seq\" BIGINT"));
        assert!(summary.ends_with("WITH (partitioning = ARRAY['dataset'])"));
        let rules = sql
            .iter()
            .find(|s| s.contains("\"rule_results\" ("))
            .unwrap();
        assert!(rules.starts_with(
            "CREATE TABLE IF NOT EXISTS \"lake\".\"quality_gold\".\"rule_results\" \
             (dataset VARCHAR, cut DATE, run_id VARCHAR, \"rule\" VARCHAR"
        ));
        assert!(rules.ends_with("ARRAY['dataset', 'cut', 'run_id'])"));
        let entities = sql.iter().find(|s| s.contains("\"entity_icd\" (")).unwrap();
        assert!(entities.contains("\"entity\" VARCHAR, \"icd\" DOUBLE, \"band\" VARCHAR"));
        assert!(entities.ends_with("ARRAY['dataset', 'cut', 'run_id'])"));
        assert!(sql.iter().any(|s| s.contains("v_entity_icd")));
        assert!(sql
            .iter()
            .any(|s| s.contains("\"job_counts\" (dataset VARCHAR, run VARCHAR")));
        let views: Vec<&&str> = (sql.iter())
            .filter(|s| s.contains("VIEW") && !s.starts_with("DROP"))
            .collect();
        assert_eq!(views.len(), 2 + DETAILS.len() + 3 + 1 + 1);
        let (definer, views): (Vec<&&str>, Vec<&&str>) = views
            .into_iter()
            .partition(|v| v.contains("SECURITY DEFINER"));
        assert_eq!(definer.len(), 3, "the entities' aggregates only");
        assert!(definer.iter().all(|v| v.contains("GROUP BY")));
        for v in views {
            assert!(v.contains("SECURITY INVOKER"));
            assert!(!v.contains("USING"), "{v}");
        }
        assert!(sql
            .iter()
            .any(|s| s.contains("WITH (partitioning = ARRAY['job_id'])")));
        assert!(sql.iter().any(|s| s.ends_with(
            "\"chart_conformity_by_rule\" ADD COLUMN IF NOT EXISTS \"rule_text\" VARCHAR"
        )));
        assert!(sql.iter().all(|s| !s.contains("MERGE")));
        // The only DROP: a retired view, by name, if it exists.
        let drops: Vec<&&str> = sql.iter().filter(|s| s.contains("DROP")).collect();
        assert_eq!(drops.len(), RETIRED_VIEWS.len());
        for (d, v) in drops.iter().zip(RETIRED_VIEWS) {
            assert_eq!(
                **d,
                format!("DROP VIEW IF EXISTS \"lake\".\"quality_gold\".\"{v}\"")
            );
        }
        assert!(!sql.iter().any(|s| s.contains("DROP TABLE")));
    }

    #[test]
    fn the_advisors_tables_are_renamed_before_any_is_made() {
        let all = install();
        let sql: Vec<&str> = all.iter().map(|s| s.sql.as_str()).collect();
        let first_create = sql
            .iter()
            .position(|s| s.starts_with("CREATE TABLE"))
            .unwrap();
        let renamed = sql
            .iter()
            .position(|s| {
                *s == "ALTER TABLE IF EXISTS \"lake\".\"quality_gold\".\"chart_advisor_offices\" \
                       RENAME TO \"lake\".\"quality_gold\".\"chart_owner_groups\""
            })
            .unwrap();
        let column = sql
            .iter()
            .position(|s| {
                *s == "ALTER TABLE IF EXISTS \"lake\".\"quality_gold\".\"chart_owner_groups\" \
                       RENAME COLUMN IF EXISTS \"office\" TO \"group_code\""
            })
            .unwrap();
        assert!(renamed < column && column < first_create);
        for (_, new) in RENAMED_TABLES {
            assert!(DETAILS.iter().any(|t| t.name == *new), "{new} is a table");
        }
        for (table, _, new) in RENAMED_COLUMNS {
            let t = DETAILS.iter().find(|t| t.name == *table).unwrap();
            assert!(t.columns.iter().any(|(n, _)| n == new), "{table}.{new}");
        }
    }
}

//! The views people read over gold (decision 0090, point 4): each table's
//! rows of its cut's current run, and the entities only aggregated.

use crate::gold::{DETAILS, GOLD, RUN_SUMMARY};
use std::collections::BTreeMap;

use quality::layers_bucket::{relocate, Catalogs, Placement};

use crate::Statement;

fn plain(sql: String) -> Statement {
    Statement { sql }
}

/// `view`'s statement (`CREATE OR REPLACE VIEW … AS <body>`, written against
/// the neutral catalogs) reading every bucket in `all` (decision 0114,
/// layers per bucket; core decision 0112's amendment of 2026-12-23: every
/// bucket's views list every bucket's rows): one part per bucket, its body
/// moved to that bucket's catalogs, `cols` named in each part, so a bucket
/// whose tables took their columns in another order (added later here, made
/// whole there) unions by name, not by place. A dataset's rows are in one
/// bucket only, so each part's current run is the dataset's. Each part
/// reads its bucket's tables and `current_run`, never another view of
/// another bucket, so no view reads itself (a `v_<table>` reads its
/// bucket's `run_summary` itself, [`OWN_RUN`]). One bucket or none: the
/// statement unchanged (moved to its bucket with the rest).
pub(crate) fn with_buckets(s: Statement, cols: &[String], all: &[Catalogs]) -> Statement {
    if all.len() < 2 {
        return s;
    }
    let Some(at) = s.sql.find(" AS ") else {
        return s;
    };
    let (head, body) = (&s.sql[..at + 4], &s.sql[at + 4..]);
    let cols = cols.join(", ");
    let parts: Vec<String> = all
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let place = Placement {
                own: c.clone(),
                others: BTreeMap::new(),
            };
            format!("SELECT {cols} FROM ({}) b{i}", relocate(body, &place))
        })
        .collect();
    plain(format!("{head}{}", parts.join(" UNION ALL ")))
}

fn keys() -> Vec<String> {
    ["dataset", "cut", "run_id"]
        .into_iter()
        .map(str::to_string)
        .collect()
}

/// `current_run`, `SECURITY INVOKER`: each cut's current run, of every
/// bucket in `all`.
pub(crate) fn current_run_view(all: &[Catalogs]) -> Statement {
    let own = plain(format!(
        "CREATE OR REPLACE VIEW {GOLD}.\"current_run\" SECURITY INVOKER AS \
         SELECT dataset, cut, max_by(run_id, run_seq) AS run_id \
         FROM \"gold\".\"quality_gold\".\"run_summary\" GROUP BY dataset, cut"
    ));
    with_buckets(own, &keys(), all)
}

/// Each cut's current run from the bucket's own `run_summary`, as a
/// subquery: a `v_<table>`'s part joins this, not the bucket's
/// `current_run` view, which unions every bucket's (each part then read
/// every bucket's run summary again: a query reading a few views over a
/// few buckets went past Trino's 150 stages). A dataset's rows are in one
/// bucket only, its runs too, so the bucket's own runs are the dataset's.
const OWN_RUN: &str = "(SELECT dataset, cut, max_by(run_id, run_seq) AS run_id \
     FROM \"gold\".\"quality_gold\".\"run_summary\" GROUP BY dataset, cut)";

/// One `v_<table>` per table, `SECURITY INVOKER`, so people's row filters
/// apply: the rows of each cut's current run, of every bucket in `all`.
pub(crate) fn current_views(all: &[Catalogs]) -> Vec<Statement> {
    std::iter::once(&RUN_SUMMARY)
        .chain(DETAILS)
        .map(|t| {
            let own = if t.name == QUEUES {
                queues_view(t)
            } else {
                plain(format!(
                    "CREATE OR REPLACE VIEW {GOLD}.\"v_{n}\" SECURITY INVOKER AS \
                     SELECT t.* FROM \"gold\".\"quality_gold\".\"{n}\" t \
                     JOIN {OWN_RUN} r \
                     ON t.dataset = r.dataset AND t.cut = r.cut AND t.run_id = r.run_id",
                    n = t.name
                ))
            };
            let mut cols = keys();
            cols.extend(t.columns.iter().map(|(n, _)| format!("\"{n}\"")));
            with_buckets(own, &cols, all)
        })
        .collect()
}

/// The remediation queues' chart table, which an `slas` job rewrites in
/// place for a cut's current run (decision 0089, ruling of 2026-12-03).
const QUEUES: &str = "chart_remediation_queues";

/// `v_chart_remediation_queues`: the current run's rows of the highest
/// `slas_seq` written for it (an evaluate's rows before the column was
/// added count as the lowest), so a reader sees one write whole while an
/// `slas` job inserts its rows and before it drops the older.
fn queues_view(t: &crate::gold::GoldTable) -> Statement {
    let cols: Vec<String> = ["dataset", "cut", "run_id"]
        .into_iter()
        .map(str::to_string)
        .chain(t.columns.iter().map(|(n, _)| format!("\"{n}\"")))
        .collect();
    plain(format!(
        "CREATE OR REPLACE VIEW {GOLD}.\"v_{n}\" SECURITY INVOKER AS \
         SELECT {cols} FROM (SELECT t.*, max(coalesce(t.slas_seq, -1)) \
         OVER (PARTITION BY t.dataset, t.cut, t.run_id) AS top_seq \
         FROM \"gold\".\"quality_gold\".\"{n}\" t \
         JOIN {OWN_RUN} r \
         ON t.dataset = r.dataset AND t.cut = r.cut AND t.run_id = r.run_id) \
         WHERE coalesce(slas_seq, -1) = top_seq",
        n = t.name,
        cols = cols.join(", "),
    ))
}

/// The entities only aggregated (decision 0090, ruling 73): people read
/// these, never `entity_icd`'s rows, so the views run as their owner
/// (`SECURITY DEFINER`); people's row filter by dataset applies to them.
pub(crate) fn entity_views() -> Vec<Statement> {
    let e = "\"gold\".\"quality_gold\".\"v_entity_icd\"";
    [
        (
            "v_icd_distribution",
            format!(
                "SELECT dataset, cut, round(least(floor(icd * 20), 19) / 20, 2) AS from_icd, \
                 count(*) AS entities FROM {e} WHERE icd IS NOT NULL GROUP BY 1, 2, 3"
            ),
        ),
        (
            "v_bands_by_segment",
            format!(
                "SELECT dataset, cut, segment, count(*) FILTER (WHERE band = 'high') AS high, \
                 count(*) FILTER (WHERE band = 'medium') AS medium, \
                 count(*) FILTER (WHERE band = 'low') AS low, count(*) AS entities \
                 FROM {e} WHERE band IS NOT NULL GROUP BY 1, 2, 3"
            ),
        ),
        (
            "v_band_transitions",
            format!(
                "WITH c AS (SELECT dataset, cut, lag(cut) OVER (PARTITION BY dataset ORDER BY cut) \
                 AS previous FROM \"gold\".\"quality_gold\".\"current_run\") \
                 SELECT c.dataset, c.cut, p.band AS from_band, n.band AS to_band, \
                 count(*) AS entities FROM c JOIN {e} n ON n.dataset = c.dataset AND n.cut = c.cut \
                 JOIN {e} p ON p.dataset = c.dataset AND p.cut = c.previous AND p.entity = n.entity \
                 WHERE n.band IS NOT NULL AND p.band IS NOT NULL GROUP BY 1, 2, 3, 4"
            ),
        ),
    ]
    .into_iter()
    .map(|(name, body)| {
        plain(format!(
            "CREATE OR REPLACE VIEW {GOLD}.\"{name}\" SECURITY DEFINER AS {body}"
        ))
    })
    .collect()
}

/// Each owner's group at the latest cut the owners' dataset gives it
/// (decision 0098): the group filter of the owners' dashboard reads it
/// beside the per-owner charts. `SECURITY INVOKER`: people's row filter
/// on `dataset` applies to the groups' rows.
pub(crate) fn owner_group_view() -> Statement {
    plain(format!(
        "CREATE OR REPLACE VIEW {GOLD}.\"v_owner_group\" SECURITY INVOKER AS \
         SELECT owner, max_by(group_code, cut) AS group_code, max_by(name, cut) AS name \
         FROM \"gold\".\"quality_gold\".\"v_chart_owner_groups\" GROUP BY owner"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_queues_view_keeps_the_highest_slas_seq_of_the_current_run() {
        let views = current_views(&[]);
        let queues: Vec<&str> = views
            .iter()
            .map(|s| s.sql.as_str())
            .filter(|s| s.contains("\"v_chart_remediation_queues\""))
            .collect();
        assert_eq!(queues.len(), 1);
        let v = queues[0];
        assert!(v.contains("SECURITY INVOKER"));
        assert!(v.contains(
            "SELECT dataset, cut, run_id, \"dimension\", \"grp\", \"open\", \"overdue\", \
             \"resolved\", \"oldest_days\", \"sla_days\", \"priority\", \"slas_seq\" FROM"
        ));
        assert!(v.contains(
            "max(coalesce(t.slas_seq, -1)) OVER (PARTITION BY t.dataset, t.cut, t.run_id)"
        ));
        assert!(v.contains("ON t.dataset = r.dataset AND t.cut = r.cut AND t.run_id = r.run_id"));
        assert!(v.ends_with("WHERE coalesce(slas_seq, -1) = top_seq"));
        assert!(!v.contains("USING"));
    }

    #[test]
    fn with_buckets_each_view_reads_every_bucket_s_tables_by_name() {
        let all: Vec<Catalogs> = [None, Some("datos-a"), Some("datos-b")]
            .into_iter()
            .map(|b| Catalogs::of(b).unwrap())
            .collect();
        let run = current_run_view(&all).sql;
        assert!(run.starts_with(
            "CREATE OR REPLACE VIEW \"lake\".\"quality_gold\".\"current_run\" SECURITY INVOKER AS \
             SELECT dataset, cut, run_id FROM (SELECT dataset, cut, max_by(run_id, run_seq) AS run_id \
             FROM \"gold_qd_lake\".\"quality_gold\".\"run_summary\" GROUP BY dataset, cut) b0 UNION ALL"
        ));
        assert!(run.ends_with(
            "FROM \"gold_datos_b\".\"quality_gold\".\"run_summary\" GROUP BY dataset, cut) b2"
        ));
        let views = current_views(&all);
        assert_eq!(views.len(), current_views(&[]).len());
        for v in &views {
            assert_eq!(v.sql.matches("UNION ALL").count(), 2, "{}", v.sql);
            // Each part reads its own bucket's table and run summary only,
            // never a view that unions every bucket.
            for c in &all {
                assert!(v.sql.contains(&format!(
                    "FROM \"{}\".\"quality_gold\".\"run_summary\" GROUP BY dataset, cut) r",
                    c.gold
                )));
            }
            assert!(!v.sql.contains("current_run"), "{}", v.sql);
            assert!(
                !v.sql.contains("\"gold\"."),
                "no neutral name left in a part"
            );
        }
        // One bucket: its own body, unmoved (the install moves it).
        assert_eq!(current_views(&all[..1])[0].sql, current_views(&[])[0].sql);
    }
}

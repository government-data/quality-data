//! The views people read over gold (decision 0090, point 4): each table's
//! rows of its cut's current run, and the entities only aggregated.

use crate::gold::{DETAILS, GOLD, RUN_SUMMARY};
use crate::Statement;

fn plain(sql: String) -> Statement {
    Statement { sql }
}

/// `view`'s statement (`CREATE OR REPLACE VIEW … AS <body>`) reading, beside
/// its own body, the same view of each layers bucket's gold (`others`, the
/// buckets' gold catalogs; decision 0114, layers per bucket): `cols` named
/// in each part, so a bucket whose tables took their columns in another
/// order (added later here, made whole there) unions by name, not by place.
/// A dataset's rows are in one bucket only, so each part's current run is
/// the dataset's. No other bucket: the statement unchanged.
pub(crate) fn with_buckets(
    s: Statement,
    view: &str,
    cols: &[String],
    others: &[String],
) -> Statement {
    if others.is_empty() {
        return s;
    }
    let Some(at) = s.sql.find(" AS ") else {
        return s;
    };
    let (head, body) = (&s.sql[..at + 4], &s.sql[at + 4..]);
    let cols = cols.join(", ");
    let mut sql = format!("{head}SELECT {cols} FROM ({body}) own");
    for g in others {
        sql.push_str(&format!(
            " UNION ALL SELECT {cols} FROM \"{g}\".\"quality_gold\".\"{view}\""
        ));
    }
    plain(sql)
}

fn keys() -> Vec<String> {
    ["dataset", "cut", "run_id"]
        .into_iter()
        .map(str::to_string)
        .collect()
}

/// `current_run` and one `v_<table>` per table, `SECURITY INVOKER`, so
/// people's row filters apply: the rows of each cut's current run, here
/// and in each layers bucket's gold (`others`).
pub(crate) fn current_views(others: &[String]) -> Vec<Statement> {
    let own = current_views_own();
    let mut tables = std::iter::once(&RUN_SUMMARY).chain(DETAILS);
    own.into_iter()
        .enumerate()
        .map(|(i, s)| {
            if i == 0 {
                return with_buckets(s, "current_run", &keys(), others);
            }
            let t = tables.next().expect("a view per table");
            let mut cols = keys();
            cols.extend(t.columns.iter().map(|(n, _)| format!("\"{n}\"")));
            with_buckets(s, &format!("v_{}", t.name), &cols, others)
        })
        .collect()
}

fn current_views_own() -> Vec<Statement> {
    let mut out = vec![plain(format!(
        "CREATE OR REPLACE VIEW {GOLD}.\"current_run\" SECURITY INVOKER AS \
         SELECT dataset, cut, max_by(run_id, run_seq) AS run_id \
         FROM \"gold\".\"quality_gold\".\"run_summary\" GROUP BY dataset, cut"
    ))];
    for t in std::iter::once(&RUN_SUMMARY).chain(DETAILS) {
        if t.name == QUEUES {
            out.push(queues_view(t));
            continue;
        }
        out.push(plain(format!(
            "CREATE OR REPLACE VIEW {GOLD}.\"v_{n}\" SECURITY INVOKER AS \
             SELECT t.* FROM \"gold\".\"quality_gold\".\"{n}\" t \
             JOIN \"gold\".\"quality_gold\".\"current_run\" r \
             ON t.dataset = r.dataset AND t.cut = r.cut AND t.run_id = r.run_id",
            n = t.name
        )));
    }
    out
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
         JOIN \"gold\".\"quality_gold\".\"current_run\" r \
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
    fn with_buckets_each_view_reads_every_bucket_s_by_name() {
        let others = vec!["gold_datos_a".to_string(), "gold_datos_b".to_string()];
        let views = current_views(&others);
        assert_eq!(views.len(), current_views(&[]).len());
        let run = &views[0].sql;
        assert!(run.starts_with("CREATE OR REPLACE VIEW \"lake\".\"quality_gold\".\"current_run\" SECURITY INVOKER AS SELECT dataset, cut, run_id FROM (SELECT"));
        assert!(run.ends_with(
            "UNION ALL SELECT dataset, cut, run_id FROM \"gold_datos_a\".\"quality_gold\".\"current_run\" \
             UNION ALL SELECT dataset, cut, run_id FROM \"gold_datos_b\".\"quality_gold\".\"current_run\""
        ));
        for v in &views[1..] {
            assert_eq!(v.sql.matches("UNION ALL").count(), 2, "{}", v.sql);
            assert!(!v.sql.contains("t.* FROM \"gold_datos"));
        }
    }
}

//! The SFC, groups, distribution and queues charts' rows (decision 0090,
//! point 3.3; decision 0089, point 2.1): `sfc_view` (decision 0104),
//! `groups_p_chart`, `largest_groups`, `groups_changed`,
//! `outliers_by_group`, `psi_by_decile` and `remediation_queues` (decision
//! 0059), ported from the PostgreSQL forms the core's chart routes ran
//! until decision 0103, over the run's gold rows (and the previous
//! evaluated cut's current run), written before the flip. Shares are
//! rounded to four decimals in decimal arithmetic, as those forms rounded;
//! groups are the dimension's source values, the empty group as `''`.

use quality_rules_sql::quote_text;

use crate::gold::GOLD;
use crate::gold_charts::{previous_run, this_run, this_run_of};
use crate::gold_owners::DEFAULT_SLA_DAYS;
use crate::gold_write::Run;
use crate::{Error, Statement};

/// The groups a chart keeps per dimension (or variable).
pub const TOP_GROUPS: usize = 15;

/// `expr` rounded to four decimals in decimal arithmetic, as a double.
fn rounded(expr: &str) -> String {
    format!("CAST(round(CAST({expr} AS DECIMAL(38, 18)), 4) AS DOUBLE)")
}

/// `part / whole`, rounded; NULL when `whole` is 0.
fn share(part: &str, whole: &str) -> String {
    format!(
        "CASE WHEN {whole} > 0 THEN {} END",
        rounded(&format!("CAST({part} AS DECIMAL(38, 18)) / {whole}"))
    )
}

/// `chart_sfc_view`'s rows (decision 0104): one cell per (field,
/// dimension) the dataset's measures declare, from the run's
/// `dimension_values` over the active records. A cell's value is the
/// share of records right (completeness: filled; accuracy: the mean of its
/// two checks, so half records count; consistency: decision 0095's value,
/// with no records to count); it passes at 90 % or more, in decimal
/// arithmetic so 89.99 % never passes, and never without a value. Missing
/// and margin are records to the threshold `0.90 n` (decision 0058), none
/// for consistency; the distance is the value less 90 %; both rounded to
/// four decimals for display only. Each row carries
/// the dataset's cells, those passing, the indicator (passing ÷ cells) and
/// its band: `target` at 100 %, `adequate` from 90 %, else `below`.
pub fn sfc_view(run: &Run<'_>) -> Result<Statement, Error> {
    const DEC: &str = "DECIMAL(38, 1)";
    Ok(Statement {
        sql: format!(
            "WITH d AS (SELECT field, dimension, kind, n_active AS n, hits_active AS h, \
             hits_2_active AS h2, sum_a_active AS a, sum_b_active AS b, value_active AS v \
             FROM {GOLD}.\"dimension_values\" WHERE {this}), \
             c AS (SELECT d.*, CASE WHEN a IS NOT NULL OR h IS NULL THEN NULL \
             WHEN h2 IS NOT NULL THEN CAST(n AS {DEC}) - CAST(h + h2 AS {DEC}) / 2 \
             ELSE CAST(n - h AS {DEC}) END AS correct, CAST(9 * n AS {DEC}) / 10 AS t FROM d), \
             s AS (SELECT field, dimension, kind, n, correct, t, \
             CASE WHEN v IS NULL OR n = 0 THEN NULL WHEN correct IS NULL THEN v \
             ELSE CAST(correct AS DOUBLE) / n END AS raw, \
             CASE WHEN v IS NULL OR n = 0 THEN false \
             WHEN correct IS NULL THEN 10 * abs(a - b) <= abs(a) \
             ELSE 10 * correct >= 9 * CAST(n AS {DEC}) END AS passes FROM c) \
             SELECT field, dimension, kind, n, CAST(correct AS DOUBLE), {value}, passes, \
             CAST(greatest(ceiling(t - correct), 0) AS BIGINT), \
             CAST(greatest(floor(correct - t), 0) AS BIGINT), {distance}, \
             count(*) OVER () AS cells, count_if(passes) OVER () AS passing, \
             {indicator}, CASE WHEN count_if(passes) OVER () = count(*) OVER () THEN 'target' \
             WHEN 10 * count_if(passes) OVER () >= 9 * count(*) OVER () THEN 'adequate' \
             ELSE 'below' END FROM s",
            this = this_run(run)?,
            value = rounded("raw"),
            distance = rounded("raw - DOUBLE '0.9'"),
            indicator = rounded("CAST(count_if(passes) OVER () AS DOUBLE) / count(*) OVER ()"),
        ),
    })
}

/// `chart_groups_p_chart`'s rows: per dimension, each group's share of
/// records with a serious failure against the dimension's, with Laney's
/// limits (the moving range of z, groups by size); the empty group left
/// out.
pub fn groups_p_chart(run: &Run<'_>) -> Result<Statement, Error> {
    Ok(Statement {
        sql: format!(
            "WITH g AS (SELECT dimension, grp, records, serious, \
             CAST(serious AS DOUBLE) / records AS p FROM {GOLD}.\"group_metrics\" \
             WHERE {this} AND grp <> '' AND records > 0), \
             pb AS (SELECT dimension, CAST(sum(serious) AS DOUBLE) / sum(records) AS p_bar \
             FROM g GROUP BY dimension), \
             s AS (SELECT g.*, pb.p_bar, sqrt(pb.p_bar * (1 - pb.p_bar) / g.records) AS sigma \
             FROM g JOIN pb ON g.dimension = pb.dimension), \
             z AS (SELECT s.*, (p - p_bar) / nullif(sigma, 0e0) AS z FROM s), \
             m AS (SELECT z.*, abs(z.z - lag(z.z) OVER (PARTITION BY dimension \
             ORDER BY records, grp)) AS mr FROM z), \
             sz AS (SELECT dimension, coalesce(avg(mr) / 1.128e0, 1e0) AS sigma_z FROM m \
             GROUP BY dimension), \
             l AS (SELECT m.*, greatest(0e0, p_bar - 3 * sigma * sigma_z) AS lcl, \
             least(1e0, p_bar + 3 * sigma * sigma_z) AS ucl \
             FROM m JOIN sz ON m.dimension = sz.dimension) \
             SELECT dimension, grp, records, serious, {p}, {p_bar}, {lcl}, {ucl}, \
             CASE WHEN p > ucl THEN 'above' WHEN p < lcl THEN 'below' ELSE 'in' END FROM l",
            this = this_run(run)?,
            p = rounded("p"),
            p_bar = rounded("p_bar"),
            lcl = rounded("lcl"),
            ucl = rounded("ucl"),
        ),
    })
}

/// `chart_largest_groups`'s rows: per dimension, its [`TOP_GROUPS`]
/// groups with the most records, each with its share of serious failures
/// and its mean ICD.
pub fn largest_groups(run: &Run<'_>) -> Result<Statement, Error> {
    Ok(Statement {
        sql: format!(
            "SELECT dimension, grp, records, serious, {serious}, {icd} \
             FROM (SELECT g.*, row_number() OVER (PARTITION BY dimension \
             ORDER BY records DESC, grp) AS n FROM {GOLD}.\"group_metrics\" g WHERE {this}) \
             WHERE n <= {TOP_GROUPS}",
            serious = share("serious", "records"),
            icd = rounded("mean_icd"),
            this = this_run(run)?,
        ),
    })
}

/// `chart_groups_changed`'s rows: per dimension, the [`TOP_GROUPS`]
/// groups whose share of serious failures moved most since the previous
/// evaluated cut, each in both; none on a first cut.
pub fn groups_changed(run: &Run<'_>) -> Result<Statement, Error> {
    let ratio = |a: &str| format!("CAST({a}.serious AS DOUBLE) / {a}.records");
    Ok(Statement {
        sql: format!(
            "WITH {previous} \
             SELECT dimension, grp, before_share, now_share, \
             CAST(round(CAST(now_share AS DECIMAL(38, 18)) \
             - CAST(before_share AS DECIMAL(38, 18)), 4) AS DOUBLE) \
             FROM (SELECT c.dimension, c.grp, {before} AS before_share, {now} AS now_share, \
             row_number() OVER (PARTITION BY c.dimension \
             ORDER BY abs({c} - {p}) DESC, c.grp) AS n \
             FROM {GOLD}.\"group_metrics\" c JOIN previous v ON true \
             JOIN {GOLD}.\"group_metrics\" p ON p.dataset = c.dataset AND p.cut = v.cut \
             AND p.run_id = v.run_id AND p.dimension = c.dimension AND p.grp = c.grp \
             WHERE {this} AND c.records > 0 AND p.records > 0) \
             WHERE n <= {TOP_GROUPS}",
            previous = previous_run(run)?,
            before = rounded(&ratio("p")),
            now = rounded(&ratio("c")),
            c = ratio("c"),
            p = ratio("p"),
            this = this_run_of(run, "c.")?,
        ),
    })
}

/// `chart_outliers_by_group`'s rows: per variable and dimension, the
/// [`TOP_GROUPS`] groups with the most outliers of the outlier amount
/// (robust z beyond 3.5 within the group), each with its share.
pub fn outliers_by_group(run: &Run<'_>) -> Result<Statement, Error> {
    Ok(Statement {
        sql: format!(
            "SELECT variable, dimension, grp, records, low, high, {share} \
             FROM (SELECT d.*, row_number() OVER (PARTITION BY variable, dimension \
             ORDER BY low + high DESC, records DESC, grp) AS n \
             FROM {GOLD}.\"distribution_checks\" d WHERE {this} AND dimension <> '') \
             WHERE n <= {TOP_GROUPS}",
            share = share("low + high", "records"),
            this = this_run(run)?,
        ),
    })
}

/// `chart_psi_by_decile`'s rows: per drift variable, the previous
/// evaluated cut's deciles as bins, each cut's share in them read off its
/// percentiles (to 1 %), and the PSI their sum; a bin empty in a cut
/// counts 0.0001; none on a first cut.
pub fn psi_by_decile(run: &Run<'_>) -> Result<Statement, Error> {
    let at = |of: &str| {
        format!(
            "CASE WHEN k = 0 THEN 0e0 WHEN k = 10 THEN 1e0 ELSE greatest(cardinality(filter({of}, \
             x -> x <= element_at(p.prev, 10 * k + 1))) - 1, 0) / 100e0 END"
        )
    };
    Ok(Statement {
        sql: format!(
            "WITH {previous}, \
             c AS (SELECT variable, percentiles AS cur FROM {GOLD}.\"distribution_checks\" \
             WHERE {this} AND dimension = '' AND percentiles IS NOT NULL), \
             p AS (SELECT d.variable, d.percentiles AS prev \
             FROM {GOLD}.\"distribution_checks\" d JOIN previous v \
             ON d.cut = v.cut AND d.run_id = v.run_id WHERE d.dataset = {dataset} \
             AND d.dimension = '' AND d.percentiles IS NOT NULL), \
             f AS (SELECT c.variable, s.k, {fa} AS fa, {fe} AS fe FROM c \
             JOIN p ON c.variable = p.variable CROSS JOIN UNNEST(sequence(0, 10)) AS s (k)), \
             b AS (SELECT variable, k, \
             greatest(fe - lag(fe) OVER (PARTITION BY variable ORDER BY k), 1e-4) AS e, \
             greatest(fa - lag(fa) OVER (PARTITION BY variable ORDER BY k), 1e-4) AS a FROM f) \
             SELECT variable, k, {e}, {a}, {psi} FROM b WHERE k > 0",
            previous = previous_run(run)?,
            this = this_run(run)?,
            dataset = quote_text(run.dataset)?,
            fa = at("c.cur"),
            fe = at("p.prev"),
            e = rounded("e"),
            a = rounded("a"),
            psi = rounded("sum((a - e) * ln(a / e)) OVER (PARTITION BY variable)"),
        ),
    })
}

/// `chart_remediation_queues`' rows: per dimension, its [`TOP_GROUPS`]
/// queues with the most open findings at the cut, each with those overdue
/// by its SLA (its group's, else its dimension's, else 30 days; the
/// latest the dataset's `remediation_slas` hold at the evaluation), those
/// resolved at the cut, its oldest open finding's age in days since the
/// cut it opened at, the open ones' summed priority, and the run's
/// `run_seq` as `slas_seq`.
pub fn remediation_queues(run: &Run<'_>) -> Result<Statement, Error> {
    let dataset = quote_text(run.dataset)?;
    Ok(Statement {
        sql: queues(&Queues {
            slas: format!("dataset = {dataset}"),
            with: String::new(),
            from: String::new(),
            scope: this_run_of(run, "f.")?,
            cut: run.cut.literal(),
            keys: &[],
            seq: run.run_seq,
        }),
    })
}

/// What a queues chart's rows are computed over: the SLAs (a condition on
/// `remediation_slas`), the findings (`f`, joined by `from` and kept by
/// `scope`, with the named queries `with` before), the cut their ages run
/// to, the columns kept before `dimension` and the `slas_seq` written.
pub(crate) struct Queues<'a> {
    pub(crate) slas: String,
    pub(crate) with: String,
    pub(crate) from: String,
    pub(crate) scope: String,
    pub(crate) cut: String,
    pub(crate) keys: &'a [&'a str],
    pub(crate) seq: i64,
}

/// The one definition of the queues chart's rows (decision 0059, point
/// 10), for an evaluate's cut and an `slas` job's current cuts alike.
pub(crate) fn queues(q: &Queues<'_>) -> String {
    let keys: String = q.keys.iter().map(|k| format!("{k}, ")).collect();
    let f_keys: String = q.keys.iter().map(|k| format!("f.{k}, ")).collect();
    format!(
        "WITH {with}s AS (SELECT dimension, grp, max_by(days, updated_at) AS days \
         FROM {GOLD}.\"remediation_slas\" WHERE {slas} GROUP BY dimension, grp), \
         q AS (SELECT {f_keys}f.dimension, f.grp, sum(f.open) AS open, \
         coalesce(sum(f.open) FILTER (WHERE date_diff('day', f.since, {cut}) > \
         coalesce(g.days, d.days, {DEFAULT_SLA_DAYS})), 0) AS overdue, \
         sum(f.resolved) AS resolved, \
         max(date_diff('day', f.since, {cut})) FILTER (WHERE f.open > 0) AS oldest_days, \
         CAST(coalesce(max(g.days), max(d.days), {DEFAULT_SLA_DAYS}) AS BIGINT) AS sla_days, \
         sum(f.priority) AS priority FROM {GOLD}.\"queue_findings\" f{from} \
         LEFT JOIN s g ON g.dimension = f.dimension AND g.grp = f.grp \
         LEFT JOIN s d ON d.dimension = f.dimension AND d.grp IS NULL \
         WHERE {scope} GROUP BY {f_keys}f.dimension, f.grp) \
         SELECT {keys}dimension, grp, open, overdue, resolved, oldest_days, sla_days, {priority}, \
         BIGINT '{seq}' FROM (SELECT q.*, row_number() OVER (PARTITION BY {keys}dimension \
         ORDER BY open DESC, grp) AS n FROM q) WHERE n <= {TOP_GROUPS}",
        with = q.with,
        slas = q.slas,
        from = q.from,
        scope = q.scope,
        cut = q.cut,
        seq = q.seq,
        priority = rounded("priority"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use quality_rules_sql::Cut;

    fn run(cut: &Cut) -> Run<'_> {
        Run {
            dataset: "loans",
            cut,
            run_id: "r2",
            run_seq: 7,
        }
    }

    const THIS_RUN: &str = "dataset = 'loans' AND cut = DATE '2026-10-31' AND run_id = 'r2'";

    #[test]
    fn the_cut_s_charts_read_this_runs_rows() {
        let cut = Cut::parse("2026-10-31").unwrap();
        let r = run(&cut);
        let sfc = sfc_view(&r).unwrap().sql;
        assert!(sfc.contains(&format!("{GOLD}.\"dimension_values\" WHERE {THIS_RUN})")));
        assert!(sfc.contains("value_active AS v"), "over the active records");
        assert!(sfc.contains("ELSE 10 * correct >= 9 * CAST(n AS DECIMAL(38, 1)) END AS passes"));
        let p = groups_p_chart(&r).unwrap().sql;
        assert!(p.contains(&format!("WHERE {THIS_RUN} AND grp <> '' AND records > 0")));
        assert!(p.contains("ORDER BY records, grp)) AS mr"));
        let largest = largest_groups(&r).unwrap().sql;
        assert!(largest.ends_with("WHERE n <= 15"));
        assert!(largest.contains("ORDER BY records DESC, grp"));
        let outliers = outliers_by_group(&r).unwrap().sql;
        assert!(outliers.contains(&format!("WHERE {THIS_RUN} AND dimension <> ''")));
        let queues = remediation_queues(&r).unwrap().sql;
        assert!(queues.contains("WHERE dataset = 'loans' GROUP BY dimension, grp"));
        assert!(queues.contains("coalesce(g.days, d.days, 30)"));
        assert!(queues.contains("BIGINT '7' FROM (SELECT q.*"));
        assert!(queues.contains(
            "WHERE f.dataset = 'loans' AND f.cut = DATE '2026-10-31' AND f.run_id = 'r2'"
        ));
        for s in [sfc, p, largest, outliers, queues] {
            assert!(!s.contains("previous"), "{s}");
        }
    }

    #[test]
    fn the_changes_and_the_psi_compare_with_the_previous_evaluated_cut() {
        let cut = Cut::parse("2026-10-31").unwrap();
        let r = run(&cut);
        for s in [
            groups_changed(&r).unwrap().sql,
            psi_by_decile(&r).unwrap().sql,
        ] {
            assert!(s.contains("WHERE dataset = 'loans' AND cut < DATE '2026-10-31' GROUP BY cut"));
            assert!(s.contains("s.records IS NOT NULL ORDER BY s.cut DESC LIMIT 1"));
            assert!(!s.contains('?'));
        }
        let psi = psi_by_decile(&r).unwrap().sql;
        assert!(psi.contains("element_at(p.prev, 10 * k + 1)"));
        assert!(psi.ends_with("FROM b WHERE k > 0"));
    }
}

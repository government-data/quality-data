//! The operations' states, read from the module's tables for the
//! producers: names, counts, codes and times only.

use std::collections::HashMap;

use chrono::{DateTime, NaiveDate, Utc};
use serde_json::Value;
use sqlx::PgPool;

use super::cut::{CutState, Seen, Wait, WAITING};
use super::files::{Changed, ListingFailed};
use super::ops::{CampaignSend, DatasetDeletion, Release, SourceDeletion};

/// How long a finished operation is still read: past it, the core keeps
/// it until its retention (3 days) and nothing changes it any more.
pub const RECENT_HOURS: i32 = 48;

/// How long a noted wait counts without being noted again.
pub const WAIT_MINUTES: i32 = 10;

/// Notes what `dataset`'s cut of `cut` waits for (a reason's code and what
/// it names) and until when it may wait (`until`: past it the cut goes on
/// anyway); kept from the first time while the reason is the same.
pub async fn note_wait(
    pool: &PgPool,
    dataset: &str,
    cut: NaiveDate,
    reason: &str,
    subject: Option<&str>,
    until: Option<DateTime<Utc>>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO quality.cut_waits (dataset, cut, reason, subject, until)
         VALUES ($1, $2, $3, $4, $5)
         ON CONFLICT (dataset, cut) DO UPDATE
            SET since = CASE WHEN quality.cut_waits.reason = EXCLUDED.reason
                              AND quality.cut_waits.subject IS NOT DISTINCT FROM EXCLUDED.subject
                             THEN quality.cut_waits.since ELSE now() END,
                reason = EXCLUDED.reason, subject = EXCLUDED.subject, noted_at = now(),
                until = COALESCE(EXCLUDED.until, quality.cut_waits.until)",
    )
    .bind(dataset)
    .bind(cut)
    .bind(reason)
    .bind(subject)
    .bind(until)
    .execute(pool)
    .await?;
    Ok(())
}

/// The cut no longer waits (its chain started, its fire was answered).
pub async fn clear_wait(pool: &PgPool, dataset: &str, cut: NaiveDate) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM quality.cut_waits WHERE dataset = $1 AND cut = $2")
        .bind(dataset)
        .bind(cut)
        .execute(pool)
        .await?;
    Ok(())
}

/// The kinds of a chain's steps, as a fire keeps them (`{"steps": […]}`).
pub fn chain_kinds(steps: &Value) -> Option<Vec<String>> {
    let list = steps.get("steps").unwrap_or(steps).as_array()?;
    Some(
        list.iter()
            .filter_map(|s| s.get("kind").and_then(Value::as_str).map(str::to_owned))
            .collect(),
    )
}

type CutHead = (String, NaiveDate, String, i32, DateTime<Utc>);

/// The cuts worth reading: open ones, and those fired within
/// [`RECENT_HOURS`] whose finished state (`version`) the core has not been
/// told yet.
pub async fn cuts(
    pool: &PgPool,
    told: &HashMap<String, Option<String>>,
) -> Result<Vec<CutState>, sqlx::Error> {
    let heads: Vec<CutHead> = sqlx::query_as(
        "SELECT dataset, cut, state, run, fired_at FROM quality.cuts
          WHERE state IN ('extracting', 'evaluating')
             OR fired_at > now() - make_interval(hours => $1)",
    )
    .bind(RECENT_HOURS)
    .fetch_all(pool)
    .await?;
    let (mut datasets, mut days) = (Vec::new(), Vec::new());
    for (dataset, cut, state, run, fired_at) in heads {
        let finished = matches!(state.as_str(), "done" | "failed");
        if finished {
            let probe = CutState {
                dataset: dataset.clone(),
                cut: Some(cut),
                state: Some(state),
                run,
                fired_at: Some(fired_at),
                ..CutState::default()
            };
            let key = super::key("cut", &[&dataset, &cut.to_string()]);
            if told.get(&key).and_then(Option::as_deref) == Some(&super::cut::version(&probe)) {
                continue;
            }
        }
        datasets.push(dataset);
        days.push(cut);
    }
    if datasets.is_empty() {
        return Ok(Vec::new());
    }
    let rows = full(pool, &datasets, &days).await?;
    let mut out = Vec::with_capacity(rows.len());
    for mut c in rows {
        if matches!(c.state.as_deref(), Some("extracting" | "evaluating")) {
            seen(pool, &mut c).await?;
        } else {
            c.wait = None;
        }
        out.push(c);
    }
    Ok(out)
}

#[derive(sqlx::FromRow)]
struct CutRow {
    dataset: String,
    cut: NaiveDate,
    state: String,
    run: i32,
    scheduled: bool,
    fired_at: DateTime<Utc>,
    steps: Option<Value>,
    started: bool,
    source: Option<String>,
    table_name: Option<String>,
    rows_read: Option<i64>,
    rows_loaded: Option<i64>,
    records: Option<i64>,
    not_derived: Option<i64>,
    rules: Option<i64>,
    failing: Option<i64>,
    findings: Option<i64>,
    failed_at: Option<String>,
    error: Option<String>,
    detail: Option<String>,
    reference: Option<String>,
    request_id: Option<String>,
    wait_reason: Option<String>,
    wait_subject: Option<String>,
}

async fn full(
    pool: &PgPool,
    datasets: &[String],
    days: &[NaiveDate],
) -> Result<Vec<CutState>, sqlx::Error> {
    let rows: Vec<CutRow> = sqlx::query_as(
        "SELECT c.dataset, c.cut, c.state, c.run, c.schedule_id IS NOT NULL AS scheduled,
                c.fired_at, COALESCE(f.steps, cs.steps) AS steps,
                (c.schedule_id IS NOT NULL OR cs.job IS NOT NULL) AS started,
                o.source, o.table_name, lo.rows_read, lo.rows_loaded,
                s.records, nd.not_derived, rr.rules, rr.failing, rr.findings,
                CASE WHEN c.state = 'failed' THEN COALESCE(c.failed_step,
                     CASE WHEN e.state = 'failed' THEN 'extract' ELSE 'evaluate' END) END
                    AS failed_at,
                CASE WHEN c.state = 'failed' THEN COALESCE(c.failed_class, v.error, e.error) END
                    AS error,
                m.detail, rf.reference, c.request_id, w.reason AS wait_reason,
                w.subject AS wait_subject
           FROM quality.cuts c
           JOIN unnest($1::text[], $2::date[]) AS want(dataset, cut)
             ON want.dataset = c.dataset AND want.cut = c.cut
           LEFT JOIN quality.schedule_fires f
             ON f.schedule = c.schedule_id AND f.fire_at = c.due_at
           LEFT JOIN quality.chain_starts cs ON cs.job = c.extract_job
           LEFT JOIN quality.cut_origins o ON o.dataset = c.dataset AND o.cut = c.cut
           LEFT JOIN LATERAL (
                SELECT l.rows_read, l.rows_loaded FROM quality.load_observations l
                 WHERE l.dataset = c.dataset AND l.cut = c.cut AND l.at >= c.fired_at
                 ORDER BY l.at DESC LIMIT 1) lo ON true
           LEFT JOIN quality.run_summary s
             ON c.state = 'done' AND s.dataset = c.dataset AND s.cut = c.cut
           LEFT JOIN LATERAL (
                SELECT (st->'rows'->0->>0)::bigint AS not_derived
                  FROM quality.job_bundles b
                  JOIN quality.job_reports r ON r.run = b.run,
                       jsonb_array_elements(r.report->'statements') st
                 WHERE b.kind = 'derive' AND b.dataset = c.dataset AND b.cut = c.cut
                   AND r.state = 'done' AND r.received_at >= c.fired_at
                   AND st->>'id' = 'not_derived'
                 ORDER BY r.received_at DESC
                 LIMIT 1) nd ON true
           LEFT JOIN LATERAL (
                SELECT count(*) AS rules, count(*) FILTER (WHERE r.failures > 0) AS failing,
                       sum(r.failures)::bigint AS findings
                  FROM quality.rule_results r
                 WHERE c.state = 'done' AND r.dataset = c.dataset AND r.cut = c.cut
                HAVING count(*) > 0) rr ON true
           LEFT JOIN LATERAL (
                SELECT st->>'message' AS detail
                  FROM quality.job_bundles b
                  JOIN quality.job_reports r ON r.run = b.run,
                       jsonb_array_elements(r.report->'statements') st
                 WHERE c.state = 'failed' AND b.dataset = c.dataset AND b.cut = c.cut
                   AND r.state = 'failed' AND r.received_at >= c.fired_at
                   AND st->>'state' = 'failed' AND st ? 'message'
                 ORDER BY r.received_at DESC
                 LIMIT 1) m ON true
           LEFT JOIN quality.reference_refusals rf
             ON rf.dataset = c.dataset AND rf.cut = c.cut AND c.state = 'failed'
            AND rf.class = c.failed_class
           LEFT JOIN quality.cut_waits w
             ON w.dataset = c.dataset AND w.cut = c.cut
            AND w.noted_at > now() - make_interval(mins => $3)
           LEFT JOIN quality.jobs e ON e.id = c.extract_job
           LEFT JOIN quality.jobs v ON v.id = c.evaluate_job",
    )
    .bind(datasets)
    .bind(days)
    .bind(WAIT_MINUTES)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(state_of).collect())
}

fn state_of(r: CutRow) -> CutState {
    // A wait noted counts only while the chain has not started.
    let wait = match (r.wait_reason, r.started) {
        (Some(reason), false) => Some(Wait {
            reason,
            subject: r.wait_subject,
        }),
        _ => None,
    };
    CutState {
        dataset: r.dataset,
        cut: Some(r.cut),
        state: Some(r.state),
        run: r.run,
        scheduled: r.scheduled,
        fired_at: Some(r.fired_at),
        chain: r.steps.as_ref().and_then(chain_kinds),
        started: r.started,
        seen: Vec::new(),
        wait,
        source: r.source,
        table: r.table_name,
        rows_read: r.rows_read,
        rows_loaded: r.rows_loaded,
        records: r.records,
        not_derived: r.not_derived.filter(|n| *n > 0),
        rules: match (r.rules, r.failing, r.findings) {
            (Some(a), Some(b), Some(c)) => Some((a, b, c)),
            _ => None,
        },
        failed_at: r.failed_at,
        error: r.error,
        detail: r.detail.map(|d| crate::job_failure::one_line(&d)),
        reference: r.reference,
        request_id: r.request_id,
    }
}

/// The steps an open cut's runs reached since it was opened, and a waiting
/// refusal newer than all of them.
async fn seen(pool: &PgPool, c: &mut CutState) -> Result<(), sqlx::Error> {
    let (Some(cut), Some(since)) = (c.cut, c.fired_at) else {
        return Ok(());
    };
    let rows: Vec<(String, bool, DateTime<Utc>)> = sqlx::query_as(
        "SELECT kind, done, at FROM (
            SELECT b.kind, COALESCE(r.state = 'done', false) AS done, b.created_at AS at
              FROM quality.job_bundles b LEFT JOIN quality.job_reports r ON r.run = b.run
             WHERE b.dataset = $1 AND (b.cut = $2 OR b.cut IS NULL) AND b.created_at >= $3
            UNION ALL
            SELECT 'convert', false, max(p.picked_at) FROM quality.file_picks p
             WHERE p.dataset = $1 AND p.cut = $2 AND p.picked_at >= $3
            HAVING count(*) > 0
         ) s ORDER BY at",
    )
    .bind(&c.dataset)
    .bind(cut)
    .bind(since)
    .fetch_all(pool)
    .await?;
    let newest = rows.last().map(|(_, _, at)| *at);
    c.seen = rows
        .into_iter()
        .map(|(kind, done, _)| Seen { kind, done })
        .collect();
    let refusal: Option<(String, DateTime<Utc>)> = sqlx::query_as(
        "SELECT class, refused_at FROM quality.bundle_refusals
          WHERE dataset = $1 AND (cut = $2 OR cut IS NULL) AND refused_at >= $3
          ORDER BY refused_at DESC LIMIT 1",
    )
    .bind(&c.dataset)
    .bind(cut)
    .bind(since)
    .fetch_optional(pool)
    .await?;
    if let Some((class, at)) = refusal {
        if WAITING.contains(&class.as_str()) && newest.is_none_or(|n| at > n) {
            c.wait = Some(Wait {
                reason: class,
                subject: None,
            });
        }
    }
    Ok(())
}

/// The fires (and opened cuts) that wait with no cut of theirs opened since.
pub async fn waits_only(pool: &PgPool) -> Result<Vec<CutState>, sqlx::Error> {
    let rows: Vec<(String, NaiveDate, String, Option<String>)> = sqlx::query_as(
        "SELECT w.dataset, w.cut, w.reason, w.subject FROM quality.cut_waits w
          WHERE w.noted_at > now() - make_interval(mins => $1)
            AND NOT EXISTS (SELECT 1 FROM quality.cuts c
                             WHERE c.dataset = w.dataset AND c.cut = w.cut
                               AND c.fired_at >= w.since - interval '1 minute')",
    )
    .bind(WAIT_MINUTES)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(dataset, cut, reason, subject)| CutState {
            dataset,
            cut: Some(cut),
            scheduled: true,
            run: 1,
            wait: Some(Wait { reason, subject }),
            ..CutState::default()
        })
        .collect())
}

/// Forgets the waits not noted again for [`WAIT_MINUTES`].
pub async fn forget_stale_waits(pool: &PgPool) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM quality.cut_waits WHERE noted_at < now() - make_interval(mins => $1)")
        .bind(WAIT_MINUTES)
        .execute(pool)
        .await?;
    Ok(())
}

/// Each files source whose newest listing failed, within [`RECENT_HOURS`].
pub async fn listings_failed(pool: &PgPool) -> Result<Vec<ListingFailed>, sqlx::Error> {
    let rows: Vec<(String, String, DateTime<Utc>)> = sqlx::query_as(
        "SELECT source, error, listed_at FROM (
            SELECT DISTINCT ON (source) source, error, listed_at FROM quality.source_listings
             ORDER BY source, listed_at DESC) l
          WHERE error IS NOT NULL AND listed_at > now() - make_interval(hours => $1)
            AND EXISTS (SELECT 1 FROM quality.sources s WHERE s.name = l.source)",
    )
    .bind(RECENT_HOURS)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(source, error, listed_at)| ListingFailed {
            source,
            error,
            listed_at,
        })
        .collect())
}

/// Each set with files whose structure changed and nobody decided on.
pub async fn changed_files(pool: &PgPool) -> Result<Vec<Changed>, sqlx::Error> {
    let rows: Vec<(String, String, i64, Option<String>)> = sqlx::query_as(
        "SELECT source, series, count(*),
                (array_agg(name ORDER BY checked_at DESC))[1]
           FROM quality.file_checks WHERE state = 'changed'
          GROUP BY source, series",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(source, set, files, newest)| Changed {
            source,
            set,
            files,
            newest,
        })
        .collect())
}

/// Sources deleted within [`RECENT_HOURS`] or still being deleted.
pub async fn source_deletions(pool: &PgPool) -> Result<Vec<SourceDeletion>, sqlx::Error> {
    let rows: Vec<(String, String, i64, i32, Option<String>, bool)> = sqlx::query_as(
        "SELECT id::text, source, objects_removed, tries, last_error, lake_done_at IS NOT NULL
           FROM quality.source_deletions
          WHERE lake_done_at IS NULL OR lake_done_at > now() - make_interval(hours => $1)",
    )
    .bind(RECENT_HOURS)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(id, source, objects_removed, tries, last_error, done)| SourceDeletion {
                id,
                source,
                objects_removed,
                tries,
                last_error,
                done,
            },
        )
        .collect())
}

/// Datasets deleted within [`RECENT_HOURS`], or whose gold rows are still
/// being removed.
pub async fn dataset_deletions(pool: &PgPool) -> Result<Vec<DatasetDeletion>, sqlx::Error> {
    let rows: Vec<(String, String, String, bool, bool)> = sqlx::query_as(
        "SELECT id::text, dataset, mode, gold_done_at IS NOT NULL, restored_at IS NOT NULL
           FROM quality.dataset_deletions
          WHERE deleted_at > now() - make_interval(hours => $1)
             OR (mode = 'all' AND gold_done_at IS NULL)",
    )
    .bind(RECENT_HOURS)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, dataset, mode, gold_done, restored)| DatasetDeletion {
            id,
            dataset,
            mode,
            gold_done,
            restored,
        })
        .collect())
}

/// The configuration releases waiting for approval.
pub async fn releases(pool: &PgPool) -> Result<Vec<Release>, sqlx::Error> {
    let rows: Vec<(String, Vec<String>, i64)> = sqlx::query_as(
        "SELECT version, datasets,
                CASE WHEN jsonb_typeof(conflicts) = 'array'
                     THEN jsonb_array_length(conflicts) ELSE 0 END::bigint
           FROM quality.configuration_releases WHERE state = 'pending_approval'",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(version, datasets, conflicts)| Release {
            version,
            datasets,
            conflicts,
        })
        .collect())
}

type SendRow = (
    String,
    String,
    String,
    String,
    Vec<String>,
    i64,
    i64,
    i64,
    i64,
    DateTime<Utc>,
);

/// Campaign sends queued within [`RECENT_HOURS`], with their deliveries
/// counted by state.
pub async fn campaign_sends(pool: &PgPool) -> Result<Vec<CampaignSend>, sqlx::Error> {
    let rows: Vec<SendRow> = sqlx::query_as(
        "SELECT s.campaign::text, c.name, s.key, s.occasion, c.datasets,
                count(d.*) FILTER (WHERE d.state = 'queued'),
                count(d.*) FILTER (WHERE d.state = 'sent'),
                count(d.*) FILTER (WHERE d.state IN ('bounced', 'failed')),
                count(d.*) FILTER (WHERE d.state = 'not_notified'),
                s.queued_at
           FROM quality.campaign_sends s
           JOIN quality.campaigns c ON c.id = s.campaign
           LEFT JOIN quality.campaign_deliveries d ON d.campaign = s.campaign AND d.key = s.key
          WHERE s.queued_at > now() - make_interval(hours => $1)
          GROUP BY s.campaign, c.name, s.key, s.occasion, c.datasets, s.queued_at",
    )
    .bind(RECENT_HOURS)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(campaign, name, send, occasion, datasets, queued, sent, failed, nn, queued_at)| {
                CampaignSend {
                    campaign,
                    name,
                    send,
                    occasion,
                    datasets,
                    queued,
                    sent,
                    failed,
                    not_notified: nn,
                    queued_at,
                }
            },
        )
        .collect())
}

/// Each series of an existing source with something to tell in the bell
/// (decision 0115): its newest load out of range still open and how many
/// are, or its newest load when that was a level shift, and that load's
/// other measures out of range; only loads judged while the source told
/// the bell.
pub async fn load_series(pool: &PgPool) -> Result<Vec<super::loads::SeriesNews>, sqlx::Error> {
    use super::loads::{RowsNews, SeriesNews};
    type Open = (
        String,
        String,
        i64,
        String,
        NaiveDate,
        i64,
        Option<f64>,
        Option<f64>,
        String,
    );
    let open: Vec<Open> = sqlx::query_as(
        "SELECT DISTINCT ON (a.source, a.source_table) a.source, a.source_table,
                count(*) OVER (PARTITION BY a.source, a.source_table) AS open,
                o.dataset, o.cut, o.rows_loaded, a.expected_low, a.expected_high, a.direction
           FROM quality.load_anomalies a
           JOIN quality.load_observations o ON o.id = a.observation
          WHERE a.state = 'open' AND o.bell
            AND EXISTS (SELECT 1 FROM quality.sources s WHERE s.name = a.source)
          ORDER BY a.source, a.source_table, a.at DESC",
    )
    .fetch_all(pool)
    .await?;
    type Newest = (
        String,
        String,
        String,
        NaiveDate,
        i64,
        Option<f64>,
        Option<f64>,
        String,
        Option<String>,
        Option<Value>,
    );
    let newest: Vec<Newest> = sqlx::query_as(
        "SELECT n.source, n.source_table, n.dataset, n.cut, n.rows_loaded, n.expected_low,
                n.expected_high, n.verdict, a.direction, n.measures
           FROM (SELECT DISTINCT ON (source, source_table) *
                   FROM quality.load_observations
                  ORDER BY source, source_table, at DESC, id DESC) n
           LEFT JOIN quality.load_anomalies a ON a.observation = n.id
          WHERE n.bell AND EXISTS (SELECT 1 FROM quality.sources s WHERE s.name = n.source)",
    )
    .fetch_all(pool)
    .await?;
    let mut out: std::collections::BTreeMap<(String, String), SeriesNews> = Default::default();
    for (source, table, count, dataset, cut, loaded, low, high, direction) in open {
        out.insert(
            (source.clone(), table.clone()),
            SeriesNews {
                source,
                table,
                open: count,
                rows: Some(RowsNews {
                    dataset,
                    cut,
                    loaded,
                    low,
                    high,
                    direction,
                    level_shift: false,
                }),
                measures: Vec::new(),
            },
        );
    }
    for (source, table, dataset, cut, loaded, low, high, verdict, direction, measures) in newest {
        let measures = measures_out(measures.as_ref(), &dataset, cut);
        let shift = verdict == "level_shift";
        if !shift && measures.is_empty() {
            continue;
        }
        let s = out
            .entry((source.clone(), table.clone()))
            .or_insert_with(|| SeriesNews {
                source,
                table,
                ..SeriesNews::default()
            });
        if shift && s.rows.is_none() {
            s.rows = Some(RowsNews {
                dataset,
                cut,
                loaded,
                low,
                high,
                direction: direction.unwrap_or_else(|| "up".into()),
                level_shift: true,
            });
        }
        s.measures = measures;
    }
    Ok(out.into_values().collect())
}

/// A load's other measures out of range, from its `measures` column.
fn measures_out(
    measures: Option<&Value>,
    dataset: &str,
    cut: NaiveDate,
) -> Vec<super::loads::MeasureNews> {
    let Some(Value::Object(m)) = measures else {
        return Vec::new();
    };
    m.iter()
        .filter_map(|(measure, v)| {
            let verdict = v["verdict"].as_str()?;
            if !matches!(verdict, "anomaly" | "level_shift") {
                return None;
            }
            Some(super::loads::MeasureNews {
                measure: measure.clone(),
                dataset: dataset.to_owned(),
                cut,
                value: v["value"].as_f64()?,
                high: v["high"].as_f64(),
                level_shift: verdict == "level_shift",
            })
        })
        .collect()
}

/// Files converted in the last week whose control totals disagree with
/// their header.
pub async fn checks_failed(pool: &PgPool) -> Result<Vec<super::files::ChecksFailed>, sqlx::Error> {
    type Row = (String, String, String, String, String, String, Vec<String>);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT source, series, part, name, sha256, fingerprint,
                ARRAY(SELECT c->>'name' FROM jsonb_array_elements(tally->'checks') c
                       WHERE (c->>'ok')::boolean IS FALSE ORDER BY 1)
           FROM quality.file_conversions
          WHERE jsonb_typeof(tally->'checks') = 'array'
            AND converted_at > now() - interval '7 days'",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(source, set, part, file, sha256, fingerprint, failed)| super::files::ChecksFailed {
                source,
                set,
                part,
                file,
                sha256,
                fingerprint,
                failed,
            },
        )
        .filter(|c| !c.failed.is_empty())
        .collect())
}

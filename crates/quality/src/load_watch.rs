//! The volume of each load, watched (decision 0115). An extract done
//! reports the rows its load brought (`loaded_rows`, and for a files source
//! `rejected_rows`); its series (the source's table, or files set, and a
//! seasonal slot) judges it against what it learned
//! (`quality_load_watch`); a load out of range is kept, logged at WARN
//! ("load out of range", which Grafana's `load_anomaly` mails), shown in
//! the metrics and told in the platform's bell (made from the kept rows by
//! [`crate::notices::loads`]). With the same learner, its other measures:
//! the share of a files load's rows rejected and how long it took (a rise
//! only, `measure` on the WARN line). The settings are the source's
//! document in the catalog (`monitoring:`), on `main`.

use std::sync::Arc;

use chrono::{Datelike, NaiveDate};
use quality_load_watch::{self as lw, Measure, Series, Settings, Verdict};
pub use quality_load_watch::{Band, Direction};
use serde_json::Value;
use sqlx::PgPool;

use crate::load_watch_metrics::{self as metrics, Newest};
use crate::load_watch_store::{self as store, Judged, Measured};
use crate::run_report_api::{RunReport, StatementState};

/// The statement whose one row is the rows a load brought.
pub const LOADED: &str = "loaded_rows";
/// The statement whose one row is the rows a files load sent to rejects.
pub const REJECTED: &str = "rejected_rows";

/// A source's document in the catalog (`catalog/sources/<source>.yaml`'s
/// `monitoring:`), on `main`.
#[async_trait::async_trait]
pub trait SourceDocuments: Send + Sync {
    /// Its text, `None` when it has none.
    async fn read(&self, source: &str) -> Result<Option<String>, String>;
    /// Writes it on `main` as `author` (`Name <e-mail>`); `main`'s commit.
    async fn write(&self, source: &str, body: &str, author: &str) -> Result<String, String>;
}

/// What the watch reaches besides the database.
#[derive(Clone, Default)]
pub struct Watch {
    pub documents: Option<Arc<dyn SourceDocuments>>,
    /// The accounts' e-mails, for who decided on a load.
    pub names: Option<Arc<dyn crate::files::AccountNames>>,
    /// The catalog's mappings, for a series' kind (a files set loaded only
    /// by new files takes no row as normal by default).
    pub catalog: Option<Arc<dyn crate::catalog::Catalog>>,
}

impl std::fmt::Debug for Watch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Watch")
            .field("documents", &self.documents.is_some())
            .field("names", &self.names.is_some())
            .field("catalog", &self.catalog.is_some())
            .finish()
    }
}

impl Watch {
    /// The kind of `dataset`'s series: [`Series::NewFiles`] for a files
    /// source's dataset whose load brings only new files, else
    /// [`Series::Rows`] (also when the catalog does not answer, logged).
    pub async fn series(&self, dataset: &str, files: bool) -> Series {
        if !files {
            return Series::Rows;
        }
        let Some(c) = &self.catalog else {
            return Series::Rows;
        };
        match c.mappings().await {
            Ok(all) => all
                .iter()
                .find(|m| m.dataset == dataset)
                .and_then(|m| crate::mapping::Mapping::parse(&m.yaml).ok())
                .map_or(Series::Rows, |m| series_of(&m, true)),
            Err(e) => {
                tracing::warn!(dataset, cause = %e, "load watch: the catalog did not answer: the series is judged as a table's");
                Series::Rows
            }
        }
    }

    /// The source's settings: its document's, else the defaults (a
    /// document that does not read, or a catalog that does not answer,
    /// gives the defaults, logged).
    pub async fn settings(&self, source: &str) -> Settings {
        let Some(docs) = &self.documents else {
            return Settings::default();
        };
        match docs.read(source).await {
            Ok(text) => lw::parse(text.as_deref()).unwrap_or_else(|e| {
                tracing::warn!(source, cause = %e, "load watch: the source's monitoring does not read: the defaults judge");
                Settings::default()
            }),
            Err(e) => {
                tracing::warn!(source, cause = %e, "load watch: the catalog did not answer: the defaults judge");
                Settings::default()
            }
        }
    }
}

/// The kind of the series `mapping` loads: a files source's (`files`)
/// `incremental` or `upsert` load brings only the files not loaded yet.
pub fn series_of(mapping: &crate::mapping::Mapping, files: bool) -> Series {
    if files && crate::files_convert::strategy(mapping).across() {
        Series::NewFiles
    } else {
        Series::Rows
    }
}

/// The one count a statement of the report read back.
fn count_of(r: &RunReport, id: &str) -> Option<i64> {
    r.statements
        .iter()
        .find(|s| s.id == id && s.state == StatementState::Done)
        .and_then(|s| s.rows.as_ref())
        .and_then(|rows| rows.first())
        .and_then(|row| row.first())
        .and_then(Value::as_i64)
        .filter(|n| *n >= 0)
}

/// The rows a report's load read, loaded and rejected: `None` without the
/// count (a runner before decision 0115). A files load read what it loaded
/// and rejected.
pub fn counts(r: &RunReport) -> Option<(Option<i64>, i64, Option<i64>)> {
    let loaded = count_of(r, LOADED)?;
    let rejected = count_of(r, REJECTED);
    let read = Some(loaded.saturating_add(rejected.unwrap_or(0)));
    Some((read, loaded, rejected))
}

/// An extract done of `dataset`'s `cut`: its load judged and kept. Never
/// fails the report: what goes wrong is logged.
pub async fn extract_done(
    pool: &PgPool,
    watch: &Watch,
    (run, dataset, cut): (&str, &str, NaiveDate),
    r: &RunReport,
) {
    if let Err(e) = judge(pool, watch, (run, dataset, cut), r).await {
        tracing::warn!(run, dataset, %cut, cause = %e, "load watch: the load was not judged");
    }
}

async fn judge(
    pool: &PgPool,
    watch: &Watch,
    (run, dataset, cut): (&str, &str, NaiveDate),
    r: &RunReport,
) -> Result<(), sqlx::Error> {
    let Some((read, loaded, rejected)) = counts(r) else {
        return Ok(());
    };
    // Where the cut read from, as its extract recorded it.
    let origin: Option<(String, String, Option<i64>)> = sqlx::query_as(
        "SELECT o.source, o.table_name,
                (extract(epoch FROM now() - b.created_at) * 1000)::bigint
           FROM quality.cut_origins o
           LEFT JOIN quality.job_bundles b ON b.run = $3
          WHERE o.dataset = $1 AND o.cut = $2",
    )
    .bind(dataset)
    .bind(cut)
    .bind(run)
    .fetch_optional(pool)
    .await?;
    let Some((source, table, duration_ms)) = origin else {
        return Ok(());
    };
    let set = files_set(pool, &source, &table).await?;
    let files = set.is_some();
    let table = set.unwrap_or(table);
    let m = Measured {
        run: run.into(),
        source,
        table,
        dataset: dataset.into(),
        cut,
        read,
        loaded,
        rejected,
        duration_ms,
    };
    let settings = watch.settings(&m.source).await;
    let series = watch.series(dataset, files).await;
    let rules = settings.rules_of(&m.table, series);
    let slot = lw::slot(&rules, cut.weekday().number_from_monday());
    let key = (m.source.as_str(), m.table.as_str(), slot);
    let mut tx = pool.begin().await?;
    let before = store::baseline_for_update(&mut tx, key).await?;
    let band = before.band(&rules);
    let rows = u64::try_from(loaded).unwrap_or(0);
    let (after, verdict) = lw::observe(before, &rules, rows);
    let mut judged = Vec::new();
    let mut learned = Vec::new();
    for (measure, value) in other_measures(&settings, &m) {
        let before = store::measure_baseline_for_update(&mut tx, key, measure).await?;
        let band = lw::band_for(&before, &rules, measure.floor());
        let (after, verdict) = lw::observe_measure(before, &rules, measure, value);
        judged.push(Judged {
            measure,
            value,
            band,
            verdict,
        });
        learned.push((measure, after));
    }
    let Some(observation) = store::keep_observation(
        &mut tx,
        &m,
        slot,
        (band, verdict),
        (&judged, settings.notify.bell),
    )
    .await?
    else {
        return Ok(());
    };
    store::keep_baseline(&mut tx, key, &after).await?;
    for (measure, after) in &learned {
        store::keep_measure_baseline(&mut tx, key, *measure, after).await?;
    }
    store::keep_anomaly(&mut tx, (observation, &m), band, verdict).await?;
    tx.commit().await?;
    metrics::set(
        &m.source,
        &m.table,
        Newest {
            read,
            loaded,
            rejected,
            band: band.map(|b| (b.low, b.high)),
            out_of_range: verdict.direction().is_some(),
            duration_ms,
        },
    );
    told(&settings, &m, (band, verdict));
    for j in &judged {
        told_measure(&settings, &m, j);
    }
    Ok(())
}

/// The load's other measures the source watches, with their values: the
/// share of rows rejected (a files load that read some) and the duration.
fn other_measures(settings: &Settings, m: &Measured) -> Vec<(Measure, f64)> {
    let mut out = Vec::new();
    if settings.measures.rejected_share {
        if let Some(rejected) = m.rejected {
            let read = m.loaded.saturating_add(rejected);
            if read > 0 {
                // Shares of counts: the precision lost past 2^53 rows does not matter.
                #[allow(clippy::cast_precision_loss)]
                out.push((Measure::RejectedShare, rejected as f64 / read as f64));
            }
        }
    }
    if settings.measures.duration {
        if let Some(ms) = m.duration_ms.filter(|ms| *ms > 0) {
            #[allow(clippy::cast_precision_loss)]
            out.push((Measure::Duration, ms as f64));
        }
    }
    out
}

/// A files source's table is its set's (`series.part`): the set's name,
/// its series alone when its part is the same.
async fn files_set(
    pool: &PgPool,
    source: &str,
    table: &str,
) -> Result<Option<String>, sqlx::Error> {
    if !crate::files_api::is_files_source(pool, source).await? {
        return Ok(None);
    }
    Ok(Some(set_name(table)))
}

/// `series.part` as a set's name: `series` when both are the same.
pub fn set_name(table: &str) -> String {
    match table.split_once('.') {
        Some((series, part)) if series.eq_ignore_ascii_case(part) => series.to_string(),
        _ => table.to_string(),
    }
}

/// Rows as a whole number, for the log.
#[allow(clippy::cast_possible_truncation)]
fn whole(rows: f64) -> i64 {
    rows.round().clamp(0.0, 9.0e15) as i64
}

/// The verdict told: a load out of range logged at WARN (the bell's
/// notice is made from the rows kept, [`crate::notices::loads`]).
fn told(settings: &Settings, m: &Measured, (band, verdict): (Option<Band>, Verdict)) {
    let Some(direction) = verdict.direction() else {
        tracing::info!(
            source = m.source, table = m.table, dataset = m.dataset, cut = %m.cut, run = m.run,
            loaded = m.loaded, verdict = verdict.label(), "load judged"
        );
        return;
    };
    let shift = matches!(verdict, Verdict::LevelShift(_));
    tracing::warn!(
        source = m.source,
        table = m.table,
        dataset = m.dataset,
        cut = %m.cut,
        run = m.run,
        measure = "rows",
        loaded = m.loaded,
        expected_low = band.map(|b| whole(b.low)),
        expected_high = band.map(|b| whole(b.high)),
        direction = direction.as_str(),
        level_shift = shift,
        notify = settings.notify.label(),
        "load out of range"
    );
}

/// One of the load's other measures told: out of range at WARN, as rows
/// are (`measure`, `value` and the band in its unit: a share, or
/// milliseconds), else nothing (its rows' line said it was judged).
fn told_measure(settings: &Settings, m: &Measured, j: &Judged) {
    let Some(direction) = j.verdict.direction() else {
        return;
    };
    tracing::warn!(
        source = m.source,
        table = m.table,
        dataset = m.dataset,
        cut = %m.cut,
        run = m.run,
        measure = j.measure.as_str(),
        value = j.value,
        loaded = m.loaded,
        expected_low = j.band.map(|b| b.low),
        expected_high = j.band.map(|b| b.high),
        direction = direction.as_str(),
        level_shift = matches!(j.verdict, Verdict::LevelShift(_)),
        notify = settings.notify.label(),
        "load out of range"
    );
}

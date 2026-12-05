//! What an extract reads by its dataset's load strategy (decision 0109),
//! recorded for its readers before it runs.

use quality::bundle_api::CompileRefused;
use quality::load_keyed::{KeyedRead, KeyedRefused};
use quality::mapping::{Corrections, Incremental, Keyed, LoadStrategy};
use quality_rules_trino::Cut;

use super::{database, TrinoJobs};

fn date(d: chrono::NaiveDate) -> Result<Cut, CompileRefused> {
    Cut::parse(&d.format("%Y-%m-%d").to_string()).map_err(|_| CompileRefused("internal"))
}

fn parsed(cut: &str, run: &str) -> Result<(chrono::NaiveDate, uuid::Uuid), CompileRefused> {
    Ok((
        cut.parse().map_err(|_| CompileRefused("job_incomplete"))?,
        uuid::Uuid::parse_str(run).map_err(|_| CompileRefused("job_incomplete"))?,
    ))
}

/// A `cdc` source's change log by its driver.
pub(super) fn change_log<'a>(
    driver: Option<&str>,
    slot: &'a str,
) -> Result<quality_rules_trino::ChangeLog<'a>, CompileRefused> {
    match driver {
        Some("sqlserver") => Ok(quality_rules_trino::ChangeLog::ChangeTracking),
        Some("postgres") => Ok(quality_rules_trino::ChangeLog::LogicalDecoding { slot }),
        _ => Err(CompileRefused("cdc_not_supported")),
    }
}

impl TrinoJobs {
    /// An incremental load's days: from the last accepted load less the
    /// overlap to the cut, a window that ends where every cut's does, and,
    /// taking corrections by fingerprint, each earlier day of the window
    /// the source changed since its last accepted load (the extra ranges).
    /// The days are recorded for its readers, the corrected ones for the
    /// dataset's history.
    pub(super) async fn incremental_read(
        &self,
        dataset: &str,
        (cut, run): (&str, &str),
        inc: &Incremental<'_>,
    ) -> Result<(u32, Vec<(Cut, Cut)>), CompileRefused> {
        let (cut, run) = parsed(cut, run)?;
        let previous = quality::load_window::loaded(&self.pool, dataset, cut, inc.days)
            .await
            .map_err(database)?;
        let (first, until) = quality::load_window::next_range(cut, inc, &previous);
        let mut ranges = vec![(first, until)];
        if inc.corrections == Corrections::Fingerprint {
            let prints = quality::load_window::fingerprints(&self.pool, dataset, cut, inc.days)
                .await
                .map_err(database)?;
            if let Some((before, now, seen)) = prints {
                let window_first = cut - chrono::Days::new(inc.days.into());
                let changed = quality::load_window::changed_days(
                    (&before, seen),
                    &now,
                    (window_first, first),
                );
                quality::load_window::record_corrections(&self.pool, run, dataset, cut, &changed)
                    .await
                    .map_err(database)?;
                ranges.extend(
                    changed
                        .iter()
                        .map(|(d, _, _)| (*d, *d + chrono::Days::new(1))),
                );
            }
        }
        quality::load_window::record(&self.pool, run, dataset, cut, &ranges)
            .await
            .map_err(database)?;
        let also = ranges[1..]
            .iter()
            .map(|(a, b)| Ok((date(*a)?, date(*b)?)))
            .collect::<Result<Vec<_>, CompileRefused>>()?;
        let days = u32::try_from((until - first).num_days()).unwrap_or(inc.days);
        Ok((days, also))
    }

    /// A keyed load's read: the whole table, or what changed since its
    /// last accepted load, the rows its field moved (`upsert`, with the
    /// days before the cut to read by it) or the changes its source's log
    /// kept (`cdc`). Recorded for its readers and the next load.
    pub(super) async fn keyed_read(
        &self,
        dataset: &str,
        (cut, run): (&str, &str),
        keyed: &Keyed<'_>,
    ) -> Result<(KeyedRead, Option<u32>), CompileRefused> {
        let (cut, run) = parsed(cut, run)?;
        let previous = quality::load_keyed::loaded(&self.pool, dataset, cut)
            .await
            .map_err(database)?;
        let version = if keyed.strategy == LoadStrategy::Cdc {
            quality::load_keyed::source_version(&self.pool, dataset, cut)
                .await
                .map_err(database)?
        } else {
            None
        };
        let read =
            quality::load_keyed::next_read(cut, keyed, &previous, version).map_err(
                |e| match e {
                    KeyedRefused::NoVersion => CompileRefused("source_version_missing"),
                    KeyedRefused::NotTracked => CompileRefused("changes_not_tracked"),
                },
            )?;
        quality::load_keyed::record(&self.pool, run, (dataset, cut), read)
            .await
            .map_err(database)?;
        let since = match read {
            KeyedRead::Since { from } => {
                Some(u32::try_from((cut - from).num_days().max(1)).unwrap_or(1))
            }
            _ => None,
        };
        Ok((read, since))
    }
}

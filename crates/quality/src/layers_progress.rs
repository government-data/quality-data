//! How far a layers bucket is from taking a files source's datasets
//! (decision 0114, layers per bucket), in the stages quality can see:
//!
//! 1. `data`: the core lists it as a data bucket;
//! 2. `layers`: the core lists it as marked for layers;
//! 3. `queued`: an install naming it was queued (quality queues one within
//!    a minute of the core's list changing);
//! 4. `catalogs`: that install made its catalogs (`lake_<b>`,
//!    `lake_maint_<b>`, `gold_<b>`) and gold: the last install done names
//!    it. Then it is `ready`.
//!
//! Each catalog alone is not seen: they are made by the install's first
//! statements, in Trino, which reports only the run's end. A failed install
//! naming the bucket after the last one done says so (`failed_at`): the
//! platform tries it again by itself (`gold_install`'s backoff).
//!
//! Pure: the facts are read by [`facts_of`], the stage worked out by
//! [`progress`].

use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::PgPool;
use utoipa::ToSchema;

/// The stages in order; `ready` is after the last.
pub const STAGES: [&str; 4] = ["data", "layers", "queued", "catalogs"];

/// The newest install naming the bucket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallFact {
    /// `queued`, `running`, `done` or `failed`.
    pub state: String,
    pub finished_at: Option<DateTime<Utc>>,
}

/// What quality knows of a bucket.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Facts {
    /// Whether the core lists it as a data bucket (none: unknown).
    pub data_bucket: Option<bool>,
    /// Whether the core lists it as marked for layers (none: unknown).
    pub marked: Option<bool>,
    /// Whether the last install done names it.
    pub installed: bool,
    /// The newest install naming it, if any.
    pub install: Option<InstallFact>,
}

/// Where the bucket stands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct LayersProgress {
    /// The stage under way (one of [`STAGES`]), or `ready`.
    pub stage: String,
    /// Stages done, of `total`.
    pub done: u8,
    pub total: u8,
    /// When the newest install naming it failed, if it failed after the
    /// last one done (the platform tries again by itself).
    #[schema(value_type = Option<String>, format = DateTime)]
    pub failed_at: Option<DateTime<Utc>>,
}

/// The bucket's stage from `f`. Unknown facts count as done when a later
/// stage shows them (an install naming it means the core marked it).
pub fn progress(f: &Facts) -> LayersProgress {
    let total = STAGES.len() as u8;
    let at = |i: usize, failed_at| LayersProgress {
        stage: STAGES.get(i).map_or("ready", |s| s).to_string(),
        done: i as u8,
        total,
        failed_at,
    };
    if f.installed {
        return at(STAGES.len(), None);
    }
    let queued = f.install.is_some();
    let marked = f.marked == Some(true) || (f.marked.is_none() && queued);
    let data = f.data_bucket == Some(true) || marked || (f.data_bucket.is_none() && queued);
    if !data {
        return at(0, None);
    }
    if !marked {
        return at(1, None);
    }
    match &f.install {
        None => at(2, None),
        Some(i) if i.state == "failed" => at(3, i.finished_at),
        // A done install naming it that is not the last done one: another
        // install came after without it (the core unmarked it meanwhile,
        // or a later list): waits for the next.
        Some(i) if i.state == "done" => at(2, None),
        Some(_) => at(3, None),
    }
}

/// Reads `bucket`'s install facts: whether the last install done names it
/// (`installed`), and the newest install naming it.
pub async fn install_facts(
    pool: &PgPool,
    bucket: &str,
    installed: bool,
) -> Result<Option<InstallFact>, sqlx::Error> {
    if installed {
        return Ok(None);
    }
    let row: Option<(String, Option<DateTime<Utc>>)> = sqlx::query_as(
        "SELECT state, finished_at FROM quality.jobs WHERE kind = $1 \
         AND parameters->'buckets' @> jsonb_build_array(jsonb_build_object('bucket', $2::text)) \
         ORDER BY created_at DESC LIMIT 1",
    )
    .bind(crate::gold_install::KIND)
    .bind(bucket)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(state, finished_at)| InstallFact { state, finished_at }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn install(state: &str) -> Option<InstallFact> {
        Some(InstallFact {
            state: state.into(),
            finished_at: None,
        })
    }

    #[test]
    fn not_a_data_bucket_then_not_marked() {
        let p = progress(&Facts {
            data_bucket: Some(false),
            marked: Some(false),
            ..Facts::default()
        });
        assert_eq!((p.stage.as_str(), p.done, p.total), ("data", 0, 4));
        let p = progress(&Facts {
            data_bucket: Some(true),
            marked: Some(false),
            ..Facts::default()
        });
        assert_eq!((p.stage.as_str(), p.done), ("layers", 1));
    }

    #[test]
    fn marked_waits_for_the_install_then_its_catalogs() {
        let marked = Facts {
            data_bucket: Some(true),
            marked: Some(true),
            ..Facts::default()
        };
        assert_eq!(progress(&marked).stage, "queued");
        for state in ["queued", "running"] {
            let p = progress(&Facts {
                install: install(state),
                ..marked.clone()
            });
            assert_eq!(
                (p.stage.as_str(), p.done, p.failed_at),
                ("catalogs", 3, None)
            );
        }
    }

    #[test]
    fn a_failed_install_is_said_with_its_time() {
        let when = DateTime::parse_from_rfc3339("2026-12-24T22:54:34Z")
            .unwrap()
            .with_timezone(&Utc);
        let p = progress(&Facts {
            data_bucket: Some(true),
            marked: Some(true),
            installed: false,
            install: Some(InstallFact {
                state: "failed".into(),
                finished_at: Some(when),
            }),
        });
        assert_eq!(
            (p.stage.as_str(), p.done, p.failed_at),
            ("catalogs", 3, Some(when))
        );
    }

    #[test]
    fn installed_is_ready_whatever_else() {
        let p = progress(&Facts {
            data_bucket: None,
            marked: None,
            installed: true,
            install: None,
        });
        assert_eq!((p.stage.as_str(), p.done, p.total), ("ready", 4, 4));
    }

    #[test]
    fn the_core_away_but_an_install_queued_counts_as_marked() {
        let p = progress(&Facts {
            install: install("running"),
            ..Facts::default()
        });
        assert_eq!(p.stage, "catalogs");
    }
}

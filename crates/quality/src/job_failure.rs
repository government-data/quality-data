//! Why a job a person asked for failed, as the person is told (2026-12-24:
//! a map failed with "No se pudo mapear ventas." and nothing else). The
//! orchestrator's `chain.finished` carries no cause, so a failed chain
//! alone says `engine`; the cause is quality's own: the bundle it refused
//! to compile for the job's run (`quality.bundle_refusals`, the code the
//! runner saw: `table_not_listed`…) or the run's failed report (its class
//! and the engine's message on the failed statement). The newer of the
//! two is the cause. Only codes and the engine's one-line message are
//! read, never a value of the data (the message may quote one, as the
//! cuts' dialog shows it, decision of 2026-12-07).

use sqlx::PgPool;
use uuid::Uuid;

/// The longest engine message passed on (as the orchestrator keeps it).
pub const MESSAGE_MAX: usize = 1000;

/// A failed job's cause.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cause {
    /// The reason's code (`table_not_listed`, `trino_unavailable`…).
    pub class: String,
    /// The engine's words on the failed statement, if a run reported any.
    pub message: Option<String>,
}

/// The cause of `job`'s failure, if quality refused its bundle or its run
/// reported one; `None` when neither did (the job's stored error stands).
pub async fn cause(pool: &PgPool, job: Uuid) -> Result<Option<Cause>, sqlx::Error> {
    let row: Option<(String, Option<String>)> = sqlx::query_as(
        "SELECT class, message FROM (
            SELECT class, NULL::text AS message, refused_at AS at
              FROM quality.bundle_refusals WHERE run = $1
            UNION ALL
            SELECT r.error_class, f.st->>'message', r.received_at
              FROM quality.job_reports r
              LEFT JOIN LATERAL (
                   SELECT st FROM jsonb_array_elements(r.report->'statements') st
                    WHERE st->>'state' = 'failed' LIMIT 1) f ON true
             WHERE r.run = $1 AND r.state = 'failed' AND r.error_class IS NOT NULL
         ) c ORDER BY at DESC LIMIT 1",
    )
    .bind(job.to_string())
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(class, message)| Cause {
        class,
        message: message.map(|m| one_line(&m)).filter(|m| !m.is_empty()),
    }))
}

/// The job's error as shown: the cause's class where the stored error
/// only says the chain failed (`engine`) or says nothing.
pub fn shown_error(stored: Option<String>, cause: Option<&Cause>) -> Option<String> {
    match (stored.as_deref(), cause) {
        (None | Some("engine" | ""), Some(c)) => Some(c.class.clone()),
        _ => stored,
    }
}

/// A message on one line, at most [`MESSAGE_MAX`] characters.
pub fn one_line(message: &str) -> String {
    let flat = message.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= MESSAGE_MAX {
        return flat;
    }
    let mut cut: String = flat.chars().take(MESSAGE_MAX - 1).collect();
    cut.push('…');
    cut
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cause(class: &str) -> Cause {
        Cause {
            class: class.into(),
            message: None,
        }
    }

    #[test]
    fn the_cause_replaces_only_a_bare_engine_or_nothing() {
        let c = cause("table_not_listed");
        assert_eq!(
            shown_error(Some("engine".into()), Some(&c)).as_deref(),
            Some("table_not_listed")
        );
        assert_eq!(
            shown_error(None, Some(&c)).as_deref(),
            Some("table_not_listed")
        );
        assert_eq!(
            shown_error(Some("cancelled".into()), Some(&c)).as_deref(),
            Some("cancelled")
        );
        assert_eq!(
            shown_error(Some("engine".into()), None).as_deref(),
            Some("engine")
        );
        assert_eq!(shown_error(None, None), None);
    }

    #[test]
    fn a_message_is_one_line_and_bounded() {
        assert_eq!(one_line("a\n  b\tc "), "a b c");
        let long = "x".repeat(MESSAGE_MAX + 50);
        let cut = one_line(&long);
        assert_eq!(cut.chars().count(), MESSAGE_MAX);
        assert!(cut.ends_with('…'));
    }
}

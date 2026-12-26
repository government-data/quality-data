//! A deleted source's process forgotten by the orchestrator (decision
//! 0118, amended 2026-12-26). A declaration only retires what it no longer
//! lists, keeping its history; a source a person deleted (confirmed and
//! audited) has no history worth keeping, so its process is asked to go
//! with its tasks' runs: [`ask`] at the deletion, [`pending`] sent to
//! `POST …/internal/module-flows/forget` after each declaration until
//! [`done`].

use sqlx::PgPool;

/// The orchestrator's folder key of `source`'s process.
#[must_use]
pub fn folder_key(source: &str) -> String {
    format!("source:{source}")
}

/// Asks for `source`'s process to be forgotten (again, if it was before).
pub async fn ask(pool: &PgPool, source: &str) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO quality.process_forgets (folder_key) VALUES ($1)
         ON CONFLICT (folder_key) DO UPDATE SET asked_at = now(), done_at = NULL",
    )
    .bind(folder_key(source))
    .execute(pool)
    .await?;
    Ok(())
}

/// The processes still to forget, oldest first.
pub async fn pending(pool: &PgPool) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT folder_key FROM quality.process_forgets WHERE done_at IS NULL
          ORDER BY asked_at LIMIT 1000",
    )
    .fetch_all(pool)
    .await
}

/// Marks `keys` done: gone from the orchestrator, or declared again.
pub async fn done(pool: &PgPool, keys: &[String]) -> Result<(), sqlx::Error> {
    if keys.is_empty() {
        return Ok(());
    }
    sqlx::query(
        "UPDATE quality.process_forgets SET done_at = now()
          WHERE folder_key = ANY($1) AND done_at IS NULL",
    )
    .bind(keys)
    .execute(pool)
    .await?;
    Ok(())
}

/// The keys of an answer of the forget route that need no more asking:
/// forgotten, or declared because the source was made again (among
/// `declared_now`, the folders just declared). One the orchestrator still
/// calls declared but quality no longer declares (its tasks not retired
/// yet) is asked again.
#[must_use]
pub fn settled(answer: &serde_json::Value, declared_now: &[String]) -> Vec<String> {
    let keys = |k: &str| -> Vec<String> {
        answer[k]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut out = keys("forgotten");
    out.extend(
        keys("declared")
            .into_iter()
            .filter(|k| declared_now.contains(k)),
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_source_is_its_process_key_and_settled_keys_are_gone_or_declared() {
        assert_eq!(folder_key("erp"), "source:erp");
        let answer = json!({"forgotten": ["source:a"], "kept_open": ["source:b"],
                            "declared": ["source:c"]});
        let now = vec!["source:c".to_string()];
        assert_eq!(settled(&answer, &now), vec!["source:a", "source:c"]);
        assert_eq!(settled(&answer, &[]), vec!["source:a"], "not retired yet");
        assert!(settled(&json!({}), &now).is_empty());
    }
}

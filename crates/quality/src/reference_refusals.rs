//! Which referenced dataset refused a cut's evaluate or domains job
//! (`quality.reference_refusals`): the failed cut and its notice name it.

use chrono::NaiveDate;
use sqlx::PgPool;

/// Keeps which referenced dataset refused `dataset`'s cut of `cut`
/// (`quality.reference_refusals`), so the failed cut names it. Best
/// effort: a failure to keep it is logged, the refusal stands.
pub async fn note(
    pool: &PgPool,
    dataset: &str,
    cut: NaiveDate,
    class: &'static str,
    reference: &str,
) {
    tracing::info!(dataset, %cut, reference, error = class, "a referenced dataset's cut is not ready");
    let kept = sqlx::query(
        "INSERT INTO quality.reference_refusals (dataset, cut, class, reference)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT (dataset, cut) DO UPDATE
            SET class = EXCLUDED.class, reference = EXCLUDED.reference, refused_at = now()",
    )
    .bind(dataset)
    .bind(cut)
    .bind(class)
    .bind(reference)
    .execute(pool)
    .await;
    if let Err(e) = kept {
        tracing::warn!(dataset, "keeping a reference's refusal: {e}");
    }
}

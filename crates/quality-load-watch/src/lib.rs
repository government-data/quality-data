//! The volume of each load, watched (decision 0115): per series (a source's
//! table, or a files source's set, and a seasonal slot) the rows each load
//! brought, judged against a robust baseline it learned; with the same
//! learner, the share of a files load's rows rejected and how long a load
//! took (a rise only). Pure: the quality
//! module stores the baselines and observations, logs, counts and notifies.

pub mod baseline;
pub mod settings;

#[cfg(test)]
mod tests;

pub use baseline::{
    accept, band_for, band_of, band_with, observe, observe_measure, Band, Baseline, Direction,
    Measure, Shift, Verdict,
};
pub use settings::{parse, write, Measures, Notify, Overrides, Rules, Series, Settings, ZeroFrom};

/// The weekdays' slots, Monday first (ISO 8601's order).
pub const WEEKDAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];

/// The slot of a load of the cut whose ISO weekday is `weekday` (1 Monday
/// to 7 Sunday): its weekday's when the series is seasonal, else `all`.
pub fn slot(r: &Rules, weekday: u32) -> &'static str {
    if !r.weekly_seasonality {
        return "all";
    }
    let i = usize::try_from(weekday.clamp(1, 7) - 1).unwrap_or(0);
    WEEKDAYS[i]
}

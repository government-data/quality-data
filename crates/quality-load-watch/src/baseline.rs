//! A series' baseline and the verdict on a new load (decision 0115).
//!
//! While it learns (fewer than `warmup_runs` loads absorbed) its center is
//! the median of the loads seen and its dispersion 1.4826 × their median
//! absolute deviation (the normal's σ). Then each load inside the band
//! moves both by an exponentially weighted step (`ALPHA`: recent loads
//! weigh more): the center towards the load, the dispersion towards
//! 1.2533 × its distance (the normal's σ from a mean absolute deviation).
//! A load outside the band is not absorbed; three in a row on the same
//! side are a level shift: the baseline starts again from them.
//!
//! A load of no row where no row is normal (`zero_is_normal`, by default a
//! files set loaded only by new files) is `Empty`: neither judged nor
//! learned, while learning too; a run of loads on one side is left as it
//! was.

use serde::{Deserialize, Serialize};

use crate::settings::Rules;

/// The weight of a new load in the moving center and dispersion.
pub const ALPHA: f64 = 0.2;
/// Loads in a row on one side that make a level shift.
pub const SHIFT_RUNS: usize = 3;
/// The loads kept to learn from.
pub const KEPT: usize = 32;
/// The band is never narrower than this many rows each side.
pub const MIN_ROWS: f64 = 1.0;

const MAD_TO_SIGMA: f64 = 1.4826;
const MEAN_ABS_TO_SIGMA: f64 = 1.2533;

/// Which side of the band a load fell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Up,
    Down,
    /// No row, when no row is not normal.
    Zero,
}

impl Direction {
    pub fn as_str(self) -> &'static str {
        match self {
            Direction::Up => "up",
            Direction::Down => "down",
            Direction::Zero => "zero",
        }
    }
}

/// The range a load is expected in.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Band {
    pub low: f64,
    pub high: f64,
}

/// Loads out of range in a row on one side.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Shift {
    pub direction: Direction,
    pub values: Vec<f64>,
}

/// What a series has learned.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Baseline {
    pub center: f64,
    pub dispersion: f64,
    /// Loads absorbed since it (re)started.
    pub n: u32,
    /// Whether its center moves by steps (else it is the median of `recent`).
    #[serde(default)]
    pub settled: bool,
    /// The last loads absorbed, at most [`KEPT`].
    #[serde(default)]
    pub recent: Vec<f64>,
    #[serde(default)]
    pub shift: Option<Shift>,
}

/// The verdict on one load.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "verdict", content = "direction")]
pub enum Verdict {
    /// Not judged: the series is off.
    Off,
    /// Absorbed while learning.
    Learning,
    /// Inside the band: absorbed.
    Normal,
    /// No row, where no row is normal (a files set with no new file): not
    /// judged against the band and not learned, so it never drags the
    /// baseline down nor counts towards its warm-up.
    Empty,
    /// Outside: not absorbed.
    Anomaly(Direction),
    /// The third in a row on one side: the baseline started again.
    LevelShift(Direction),
}

impl Verdict {
    pub fn label(self) -> &'static str {
        match self {
            Verdict::Off => "off",
            Verdict::Learning => "learning",
            Verdict::Normal => "normal",
            Verdict::Empty => "empty",
            Verdict::Anomaly(_) => "anomaly",
            Verdict::LevelShift(_) => "level_shift",
        }
    }

    pub fn direction(self) -> Option<Direction> {
        match self {
            Verdict::Anomaly(d) | Verdict::LevelShift(d) => Some(d),
            _ => None,
        }
    }
}

fn median(sorted: &[f64]) -> f64 {
    let n = sorted.len();
    match n {
        0 => 0.0,
        _ if n % 2 == 1 => sorted[n / 2],
        _ => (sorted[n / 2 - 1] + sorted[n / 2]) / 2.0,
    }
}

fn sorted(v: &[f64]) -> Vec<f64> {
    let mut s: Vec<f64> = v.iter().copied().filter(|x| x.is_finite()).collect();
    s.sort_by(f64::total_cmp);
    s
}

/// The median and the σ its median absolute deviation gives.
pub fn robust(values: &[f64]) -> (f64, f64) {
    let s = sorted(values);
    let m = median(&s);
    let dev = sorted(&s.iter().map(|x| (x - m).abs()).collect::<Vec<_>>());
    (m, MAD_TO_SIGMA * median(&dev))
}

fn finite(x: f64) -> f64 {
    if x.is_finite() {
        x.max(0.0)
    } else {
        0.0
    }
}

impl Baseline {
    /// A baseline started from `values` (a level shift's loads).
    pub fn from_values(values: &[f64], r: &Rules) -> Self {
        let mut b = Baseline::default();
        for &v in values {
            b = b.absorb(v, r);
        }
        b
    }

    /// Whether it has learned enough to judge.
    pub fn ready(&self, r: &Rules) -> bool {
        self.n >= r.warmup_runs.max(1)
    }

    /// The band, once ready.
    pub fn band(&self, r: &Rules) -> Option<Band> {
        if !self.ready(r) {
            return None;
        }
        Some(band_of(self.center, self.dispersion, r))
    }

    /// `x` learned, as an accepted or normal load.
    pub fn absorb(mut self, x: f64, r: &Rules) -> Self {
        let x = finite(x);
        self.recent.push(x);
        if self.recent.len() > KEPT {
            self.recent.remove(0);
        }
        self.n = self.n.saturating_add(1);
        if self.settled {
            let dev = (x - self.center).abs();
            self.center = finite(self.center + ALPHA * (x - self.center));
            self.dispersion =
                finite((1.0 - ALPHA) * self.dispersion + ALPHA * MEAN_ABS_TO_SIGMA * dev);
        } else {
            let (c, d) = robust(&self.recent);
            self.center = finite(c);
            self.dispersion = finite(d);
            self.settled = self.ready(r);
        }
        self
    }
}

/// The band around `center`: ±max(k·dispersion, share·center, one row),
/// never below zero.
pub fn band_of(center: f64, dispersion: f64, r: &Rules) -> Band {
    band_with(center, dispersion, r, MIN_ROWS)
}

/// As [`band_of`], at least `floor` each side.
pub fn band_with(center: f64, dispersion: f64, r: &Rules, floor: f64) -> Band {
    let half = (r.sensitivity * dispersion)
        .max(r.min_relative_band * center.abs())
        .max(floor);
    let half = finite(half);
    Band {
        low: (center - half).max(0.0),
        high: finite(center + half),
    }
}

/// The verdict on a load of `rows`, and the baseline after it.
pub fn observe(b: Baseline, r: &Rules, rows: u64) -> (Baseline, Verdict) {
    // Precision past 2^53 rows does not matter here.
    #[allow(clippy::cast_precision_loss)]
    let x = rows as f64;
    if !r.enabled {
        return (b, Verdict::Off);
    }
    if rows == 0 {
        if r.zero_normal() {
            return (b, Verdict::Empty);
        }
        return (b, Verdict::Anomaly(Direction::Zero));
    }
    judged(b, r, x, MIN_ROWS, false)
}

/// Another measure of a load, judged by the same learner: only a rise is
/// out of range (fewer rejects, or a faster load, is learned as normal).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Measure {
    /// The share of a files load's rows sent to rejects (0 to 1).
    RejectedShare,
    /// How long the load took, in milliseconds (its bundle made to its
    /// report: the runner's queue included).
    Duration,
}

impl Measure {
    pub const ALL: [Measure; 2] = [Measure::RejectedShare, Measure::Duration];

    pub fn as_str(self) -> &'static str {
        match self {
            Measure::RejectedShare => "rejected_share",
            Measure::Duration => "duration",
        }
    }

    /// The band is never narrower than this each side: two points of
    /// share, or a minute.
    pub fn floor(self) -> f64 {
        match self {
            Measure::RejectedShare => 0.02,
            Measure::Duration => 60_000.0,
        }
    }
}

/// The verdict on a load's `m` of `x` (a share, or milliseconds), and the
/// baseline after it: learned while learning and when not above the band;
/// above it out of range, three in a row a level shift, as rows are.
pub fn observe_measure(b: Baseline, r: &Rules, m: Measure, x: f64) -> (Baseline, Verdict) {
    if !r.enabled {
        return (b, Verdict::Off);
    }
    let x = finite(x);
    let x = if m == Measure::RejectedShare {
        x.min(1.0)
    } else {
        x
    };
    judged(b, r, x, m.floor(), true)
}

/// The band of `b` for a measure whose band is at least `floor` wide each
/// side, once ready.
pub fn band_for(b: &Baseline, r: &Rules, floor: f64) -> Option<Band> {
    if !b.ready(r) {
        return None;
    }
    Some(band_with(b.center, b.dispersion, r, floor))
}

fn judged(b: Baseline, r: &Rules, x: f64, floor: f64, rises_only: bool) -> (Baseline, Verdict) {
    let Some(band) = band_for(&b, r, floor) else {
        return (b.absorb(x, r), Verdict::Learning);
    };
    let direction = if !rises_only && x < band.low {
        Direction::Down
    } else if x > band.high {
        Direction::Up
    } else {
        let mut b = b.absorb(x, r);
        b.shift = None;
        return (b, Verdict::Normal);
    };
    let mut b = b;
    let mut shift = match b.shift.take() {
        Some(s) if s.direction == direction => s,
        _ => Shift {
            direction,
            values: Vec::new(),
        },
    };
    shift.values.push(x);
    if shift.values.len() >= SHIFT_RUNS {
        return (
            Baseline::from_values(&shift.values, r),
            Verdict::LevelShift(direction),
        );
    }
    b.shift = Some(shift);
    (b, Verdict::Anomaly(direction))
}

/// An anomaly accepted as normal: absorbed, and out of the run of loads
/// on its side (it no longer counts towards a level shift).
pub fn accept(mut b: Baseline, r: &Rules, rows: u64) -> Baseline {
    #[allow(clippy::cast_precision_loss)]
    let x = rows as f64;
    if let Some(s) = b.shift.as_mut() {
        if let Some(i) = s.values.iter().position(|v| *v == x) {
            s.values.remove(i);
        }
        if s.values.is_empty() {
            b.shift = None;
        }
    }
    b.absorb(x, r)
}

//! A column's steps (decision 0114, amendment of 2026-12-27, ruling 4): a
//! closed list of pure functions run, in order, on a cell's text before
//! its type reads it. No code runs: each step is one of these. A step that
//! cannot do its work sends the row to the rejects with its reason, never
//! a silent null; an empty cell passes through every step (`pad_left` too) but `map`,
//! `concat` and `constant` (an empty field is a null, whatever its steps).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::codes::RejectReason;

/// One step.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    /// The characters from `start` to `end`, 1-based and both included as
    /// an annex writes them; a negative position counts from the end (-1
    /// the last character); no `end`: to the end.
    Slice {
        start: i32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        end: Option<i32>,
    },
    /// Spaces (and U+00A0) taken off both ends.
    Trim,
    /// Leading zeros taken off (all zeros: `0`).
    StripZeros,
    /// Every space inside taken out.
    RemoveSpaces,
    /// `char` (`0` unless given) put on the left until the text is `width`
    /// characters long, as Python's `zfill` or COBOL's `PIC 9(n)` write
    /// it; a text already that long or longer is left as it is.
    PadLeft {
        width: u32,
        #[serde(rename = "char", default = "zero")]
        fill: char,
    },
    /// The text, then each named column's text (as its own steps left it;
    /// the columns come earlier in the layout), joined by `separator`.
    Concat {
        columns: Vec<String>,
        #[serde(default)]
        separator: String,
    },
    /// The `index`-th piece (1-based) of the text cut at `separator`.
    Split { separator: String, index: u32 },
    /// The value `values` gives the text; one it does not list takes
    /// `default`, or is rejected when there is none.
    Map {
        values: BTreeMap<String, String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<String>,
    },
    /// Always `value`.
    Constant { value: String },
}

fn zero() -> char {
    '0'
}

/// The widest `pad_left` (characters).
pub const MAX_PAD: u32 = 1000;

impl Step {
    /// The step's name, as the texts and the audit say it.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::Slice { .. } => "slice",
            Self::Trim => "trim",
            Self::StripZeros => "strip_zeros",
            Self::RemoveSpaces => "remove_spaces",
            Self::PadLeft { .. } => "pad_left",
            Self::Concat { .. } => "concat",
            Self::Split { .. } => "split",
            Self::Map { .. } => "map",
            Self::Constant { .. } => "constant",
        }
    }

    /// The columns it reads besides its own.
    #[must_use]
    pub fn reads(&self) -> &[String] {
        match self {
            Self::Concat { columns, .. } => columns,
            _ => &[],
        }
    }

    /// Why the step cannot be kept as written, if it cannot.
    #[must_use]
    pub fn invalid(&self) -> Option<&'static str> {
        match self {
            Self::Slice { start, end } => {
                let bad = *start == 0
                    || end.is_some_and(|e| e == 0)
                    || matches!((start, end), (s, Some(e)) if s.signum() == e.signum() && e < s);
                bad.then_some("step_slice")
            }
            Self::Split { separator, index } => {
                (separator.is_empty() || *index == 0).then_some("step_split")
            }
            Self::Concat { columns, .. } => columns.is_empty().then_some("step_concat"),
            Self::Map { values, .. } => values.is_empty().then_some("step_map"),
            Self::PadLeft { width, fill } => {
                (*width == 0 || *width > MAX_PAD || fill.is_control()).then_some("step_pad_left")
            }
            _ => None,
        }
    }
}

fn spaces(c: char) -> bool {
    c == ' ' || c == '\u{a0}' || c == '\t'
}

/// The characters `start..=end` (1-based, negative from the end) of a text
/// of `len` characters, as a range of indexes; `None` out of range.
#[must_use]
pub fn slice_range(len: usize, start: i32, end: Option<i32>) -> Option<std::ops::Range<usize>> {
    let len = i64::try_from(len).ok()?;
    let at = |p: i32| -> i64 {
        let p = i64::from(p);
        if p < 0 {
            len + p + 1
        } else {
            p
        }
    };
    let (s, e) = (at(start), end.map_or(len, at));
    if s < 1 || s > len || e < s || e > len {
        return None;
    }
    Some(usize::try_from(s - 1).ok()?..usize::try_from(e).ok()?)
}

/// Runs `step` on `text`; `earlier` gives an earlier column's text.
pub fn apply(
    step: &Step,
    text: &str,
    earlier: &dyn Fn(&str) -> Option<String>,
) -> Result<String, RejectReason> {
    let empty = text.is_empty();
    match step {
        Step::Slice { start, end } => {
            if empty {
                return Ok(String::new());
            }
            let chars: Vec<char> = text.chars().collect();
            slice_range(chars.len(), *start, *end)
                .map(|r| chars[r].iter().collect())
                .ok_or(RejectReason::ValueSliceOutOfRange)
        }
        Step::Trim => Ok(text.trim_matches(spaces).to_owned()),
        Step::StripZeros => {
            let t = text.trim_start_matches('0');
            Ok(if t.is_empty() && !empty {
                "0".into()
            } else {
                t.to_owned()
            })
        }
        Step::RemoveSpaces => Ok(text.chars().filter(|c| !spaces(*c)).collect()),
        Step::PadLeft { width, fill } => {
            let len = text.chars().count();
            let want = *width as usize;
            if empty || len >= want {
                return Ok(text.to_owned());
            }
            let mut out: String = std::iter::repeat_n(*fill, want - len).collect();
            out.push_str(text);
            Ok(out)
        }
        Step::Concat { columns, separator } => {
            let mut parts = vec![text.to_owned()];
            for c in columns {
                parts.push(earlier(c).unwrap_or_default());
            }
            if parts.iter().all(String::is_empty) {
                return Ok(String::new());
            }
            Ok(parts.join(separator))
        }
        Step::Split { separator, index } => {
            if empty {
                return Ok(String::new());
            }
            text.split(separator.as_str())
                .nth((*index as usize).saturating_sub(1))
                .map(str::to_owned)
                .ok_or(RejectReason::ValueSplitMissing)
        }
        Step::Map { values, default } => match (values.get(text), default) {
            (Some(v), _) => Ok(v.clone()),
            (None, Some(d)) => Ok(d.clone()),
            (None, None) if empty => Ok(String::new()),
            (None, None) => Err(RejectReason::ValueNotMapped),
        },
        Step::Constant { value } => Ok(value.clone()),
    }
}

/// Runs every step in order: the text the last one leaves, or the reason
/// the first that could not do its work gives.
pub fn run(
    steps: &[Step],
    text: &str,
    earlier: &dyn Fn(&str) -> Option<String>,
) -> Result<String, RejectReason> {
    let mut t = text.to_owned();
    for s in steps {
        t = apply(s, &t, earlier)?;
    }
    Ok(t)
}

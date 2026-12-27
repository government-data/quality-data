//! Dates by form (decision 0114, amendment of 2026-12-27, ruling 4): the
//! forms of [`DateFormat`], read and written. A two-digit year takes its
//! century from a declared pivot: below it 20yy, from it 19yy (pivot 50:
//! `49` is 2049, `50` is 1950). Pure.

use crate::dates::{civil, days};
use crate::types::DateFormat;

/// The digits of `b[r]` as a number, if all are digits.
fn num(b: &[u8], r: std::ops::Range<usize>) -> Option<i32> {
    let p = b.get(r)?;
    p.iter()
        .all(u8::is_ascii_digit)
        .then(|| p.iter().fold(0, |a, c| a * 10 + i32::from(c - b'0')))
}

/// A two-digit year under `pivot`.
#[must_use]
pub fn century(yy: i32, pivot: u8) -> i32 {
    if yy < i32::from(pivot) {
        2000 + yy
    } else {
        1900 + yy
    }
}

/// Days since 1970-01-01 of a real date written in `format`; years of four
/// digits are 1000–9999, two-digit years need `pivot`.
#[must_use]
pub fn read(s: &str, format: DateFormat, pivot: Option<u8>) -> Option<i32> {
    use DateFormat::*;
    let b = s.as_bytes();
    let short = |yy: i32| pivot.map(|p| century(yy, p));
    let sep = |i: usize, c: u8| b.get(i) == Some(&c);
    let (y, m, d) = match format {
        Dmy if b.len() == 10 && sep(2, b'/') && sep(5, b'/') => {
            (num(b, 6..10)?, num(b, 3..5)?, num(b, 0..2)?)
        }
        Iso if b.len() == 10 && sep(4, b'-') && sep(7, b'-') => {
            (num(b, 0..4)?, num(b, 5..7)?, num(b, 8..10)?)
        }
        Compact if b.len() == 8 => (num(b, 0..4)?, num(b, 4..6)?, num(b, 6..8)?),
        DmyCompact if b.len() == 8 => (num(b, 4..8)?, num(b, 2..4)?, num(b, 0..2)?),
        Mdy if b.len() == 10 && sep(2, b'/') && sep(5, b'/') => {
            (num(b, 6..10)?, num(b, 0..2)?, num(b, 3..5)?)
        }
        DmyShort if b.len() == 8 && sep(2, b'/') && sep(5, b'/') => {
            (short(num(b, 6..8)?)?, num(b, 3..5)?, num(b, 0..2)?)
        }
        DmyCompactShort if b.len() == 6 => (short(num(b, 4..6)?)?, num(b, 2..4)?, num(b, 0..2)?),
        CompactShort if b.len() == 6 => (short(num(b, 0..2)?)?, num(b, 2..4)?, num(b, 4..6)?),
        _ => return None,
    };
    if y < 1000 {
        return None;
    }
    days(y, m, d)
}

/// A date written in `format` (a two-digit year's last two digits).
#[must_use]
pub fn render(d: i32, format: DateFormat) -> String {
    use DateFormat::*;
    let (y, m, dd) = civil(d);
    let yy = y.rem_euclid(100);
    match format {
        Dmy => format!("{dd:02}/{m:02}/{y:04}"),
        Iso => format!("{y:04}-{m:02}-{dd:02}"),
        Compact => format!("{y:04}{m:02}{dd:02}"),
        DmyCompact => format!("{dd:02}{m:02}{y:04}"),
        Mdy => format!("{m:02}/{dd:02}/{y:04}"),
        DmyShort => format!("{dd:02}/{m:02}/{yy:02}"),
        DmyCompactShort => format!("{dd:02}{m:02}{yy:02}"),
        CompactShort => format!("{yy:02}{m:02}{dd:02}"),
    }
}

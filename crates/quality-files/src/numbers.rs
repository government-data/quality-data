//! Decimals in the forms regulators' planos write them (decision 0114,
//! amendment of 2026-12-27, ruling 4): zero-padded, the point implied (the
//! last digits are the decimals), a sign after the digits, a rate written
//! ×100. Pure.

use crate::types::{decimal, ColumnType};

/// The digits a `percent` text keeps fewer than the column's scale.
const PERCENT: u8 = 2;

/// The scale a decimal's text is written with: the column's, two fewer
/// for a rate written ×100 (`None`: a rate with a scale under two).
#[must_use]
pub fn written_scale(scale: u8, percent: bool) -> Option<u8> {
    if percent {
        scale.checked_sub(PERCENT)
    } else {
        Some(scale)
    }
}

/// A decimal cell's unscaled value at the column's scale, or `None`.
#[must_use]
pub(crate) fn read(ty: &ColumnType, cell: &str) -> Option<i128> {
    let ColumnType::Decimal {
        point,
        grouping,
        scale,
        implied,
        trailing_sign,
        percent,
    } = ty
    else {
        return None;
    };
    let ws = written_scale(*scale, *percent)?;
    let mut text = cell.to_owned();
    if *trailing_sign {
        if let Some(body) = text.strip_suffix('-') {
            text = format!("-{}", body.trim_end());
        } else if let Some(body) = text.strip_suffix('+') {
            text = body.trim_end().to_owned();
        }
    }
    if *implied {
        let (neg, digits) = match text.strip_prefix('-') {
            Some(d) => (true, d),
            None => (false, text.strip_prefix('+').unwrap_or(&text)),
        };
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let d = digits.trim_start_matches('0');
        if d.len() > crate::DECIMAL_PRECISION as usize {
            return None;
        }
        let v: i128 = if d.is_empty() { 0 } else { d.parse().ok()? };
        // The written value at `ws` is `v`; at the column's scale the same
        // digits (a rate's ×100 is the two decimals it lacks).
        return Some(if neg { -v } else { v });
    }
    decimal(&text, *point, *grouping, ws)
}

/// A value as a column of this form writes it: [`read`] gives it back.
#[must_use]
pub(crate) fn render(ty: &ColumnType, unscaled: i128) -> String {
    let ColumnType::Decimal {
        point,
        scale,
        implied,
        trailing_sign,
        percent,
        ..
    } = ty
    else {
        return unscaled.to_string();
    };
    let ws = written_scale(*scale, *percent).unwrap_or(0);
    let neg = unscaled < 0;
    let abs = unscaled.unsigned_abs();
    let body = if *implied {
        abs.to_string()
    } else {
        let p = 10u128.pow(u32::from(ws));
        match ws {
            0 => (abs / p).to_string(),
            _ => format!("{}{point}{:0w$}", abs / p, abs % p, w = ws as usize),
        }
    };
    match (neg, *trailing_sign) {
        (false, _) => body,
        (true, true) => format!("{body}-"),
        (true, false) => format!("-{body}"),
    }
}

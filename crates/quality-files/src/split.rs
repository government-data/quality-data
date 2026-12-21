//! Fields of delimited text. A quote opens a field only at its start
//! (RFC 4180): inside, a doubled quote is one quote and a single one closes
//! it; a quote in the middle of an unquoted field is a character (`5"`).
//! One state machine, [`Scan`], cuts records out of raw bytes
//! ([`crate::Records`]) and fields out of text ([`split`]), so both agree
//! on where a quoted field ends.

/// What a character is to the scanner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Class {
    Separator,
    Quote,
    Newline,
    Other,
}

/// Where the scanner is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scan {
    FieldStart,
    Unquoted,
    Quoted,
    /// A quote seen inside a quoted field: doubled (escape) or closing.
    QuoteInQuoted,
}

/// What a step does with the character.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Act {
    /// Part of the field's text.
    Keep,
    /// Markup: an opening or closing quote.
    Drop,
    /// The field ends.
    EndField,
    /// The record ends.
    EndRecord,
}

impl Scan {
    pub(crate) fn step(self, c: Class) -> (Scan, Act) {
        use {Act::*, Class::*, Scan::*};
        match (self, c) {
            (Quoted, Quote) => (QuoteInQuoted, Drop),
            (Quoted, _) => (Quoted, Keep),
            (QuoteInQuoted, Quote) => (Quoted, Keep),
            (FieldStart, Quote) => (Quoted, Drop),
            (_, Separator) => (FieldStart, EndField),
            (_, Newline) => (FieldStart, EndRecord),
            (_, _) => (Unquoted, Keep),
        }
    }
}

pub(crate) fn class(c: char, sep: Option<char>, quote: Option<char>) -> Class {
    match c {
        '\n' => Class::Newline,
        _ if Some(c) == sep => Class::Separator,
        _ if Some(c) == quote => Class::Quote,
        _ => Class::Other,
    }
}

/// The records of a text, each a list of fields; a record ends at a newline
/// outside quotes (a `\r` before it dropped). Stops after `limit` records.
pub fn records(
    text: &str,
    sep: Option<char>,
    quote: Option<char>,
    limit: usize,
) -> Vec<Vec<String>> {
    let mut out = Vec::new();
    let mut fields = Vec::new();
    let mut cur = String::new();
    let mut state = Scan::FieldStart;
    let mut started = false;
    for c in text.chars() {
        if out.len() >= limit {
            return out;
        }
        let (next, act) = state.step(class(c, sep, quote));
        started = true;
        match act {
            Act::Keep => cur.push(c),
            Act::Drop => {}
            Act::EndField => fields.push(std::mem::take(&mut cur)),
            Act::EndRecord => {
                if state != Scan::QuoteInQuoted && cur.ends_with('\r') {
                    cur.pop();
                }
                fields.push(std::mem::take(&mut cur));
                out.push(std::mem::take(&mut fields));
                started = false;
            }
        }
        state = next;
    }
    if started && out.len() < limit {
        fields.push(cur);
        out.push(fields);
    }
    out
}

/// One record's fields (its text has no newline outside quotes).
pub fn split(record: &str, sep: Option<char>, quote: Option<char>) -> Vec<String> {
    records(record, sep, quote, 1)
        .pop()
        .unwrap_or_else(|| vec![String::new()])
}

/// Cells written as one record: a cell holding the separator, the quote, a
/// newline or a `\r`, or starting with the quote, is quoted (its quotes
/// doubled); `split(join(cells)) == cells` whenever a quote is given or no
/// cell needs one. `None`: a cell needs quoting and there is no quote.
pub fn join(cells: &[String], sep: Option<char>, quote: Option<char>) -> Option<String> {
    let mut out = String::new();
    for (i, c) in cells.iter().enumerate() {
        if i > 0 {
            out.push(sep?);
        }
        let needs = c.contains(['\n', '\r'])
            || sep.is_some_and(|s| c.contains(s))
            || quote.is_some_and(|q| c.starts_with(q));
        match (needs, quote) {
            (false, _) => out.push_str(c),
            (true, Some(q)) => {
                out.push(q);
                out.push_str(&c.replace(q, &format!("{q}{q}")));
                out.push(q);
            }
            (true, None) => return None,
        }
    }
    Some(out)
}

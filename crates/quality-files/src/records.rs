//! Records cut out of a file's raw bytes, each with its line and byte
//! offset (decision 0114, point 5: `_line`, `_offset`), streamed from a
//! reader the shell passes in. Separators, quotes and newlines are ASCII,
//! so the cut is made on code units without decoding: a UTF-8 or
//! Windows-1252 byte ≥ 0x80 or a UTF-16 unit ≥ 0x80 is never one of them.

use std::io::{self, Read};

use crate::encoding::Encoding;
use crate::layout::Layout;
use crate::split::{Act, Class, Scan};

/// One record as it is in the file: its bytes without the line's end
/// (`\n`, and a `\r` before it), the line it starts on (1-based, the
/// header counted) and the byte offset of its first byte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawRecord {
    pub line: u64,
    pub offset: u64,
    pub bytes: Vec<u8>,
}

/// Why records could not be cut.
#[derive(Debug)]
pub enum ReadError {
    Io(io::Error),
    /// A record longer than the limit: an unclosed quote, or not text
    /// (`file_unreadable`).
    RecordTooLong {
        line: u64,
        offset: u64,
    },
}

impl From<io::Error> for ReadError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// The longest record read by default (1 MiB).
pub const MAX_RECORD: usize = 1 << 20;

/// The records of a delimited file, in order.
#[derive(Debug)]
pub struct Records<R> {
    src: R,
    buf: Vec<u8>,
    /// Where the next record starts in `buf`, and its file offset.
    start: usize,
    offset: u64,
    line: u64,
    encoding: Encoding,
    sep: Option<char>,
    quote: Option<char>,
    eof: bool,
    max: usize,
    /// A BOM still to be skipped at the file's start.
    at_start: bool,
}

impl<R: Read> Records<R> {
    /// From the start of a file: its BOM (if any) skipped.
    pub fn new(src: R, layout: &Layout) -> Self {
        let mut r = Self::at(src, layout, 0, 1);
        r.at_start = true;
        r
    }

    /// From a reader positioned at `offset` of the file, where line `line`
    /// begins (see [`line_at`]).
    pub fn at(src: R, layout: &Layout, offset: u64, line: u64) -> Self {
        let (sep, quote) = layout.delimiters();
        Self {
            src,
            buf: Vec::with_capacity(64 * 1024),
            start: 0,
            offset,
            line,
            encoding: layout.encoding.value,
            sep,
            quote,
            eof: false,
            max: MAX_RECORD,
            at_start: false,
        }
    }

    /// Another limit for a record's length.
    pub fn with_max_record(mut self, bytes: usize) -> Self {
        self.max = bytes;
        self
    }

    fn class(&self, u: u16) -> Class {
        match u {
            0x0A => Class::Newline,
            _ if u < 0x80 && self.sep.map(|c| c as u16) == Some(u) => Class::Separator,
            _ if u < 0x80 && self.quote.map(|c| c as u16) == Some(u) => Class::Quote,
            _ => Class::Other,
        }
    }

    /// More bytes into the buffer (the consumed part dropped first);
    /// `false` at the end of the file.
    fn fill(&mut self) -> io::Result<bool> {
        if self.start > 0 {
            self.buf.drain(..self.start);
            self.start = 0;
        }
        let have = self.buf.len();
        self.buf.resize(have + 64 * 1024, 0);
        let n = loop {
            match self.src.read(&mut self.buf[have..]) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                other => break other,
            }
        };
        self.buf.truncate(have + n.as_ref().map_or(0, |n| *n));
        Ok(n? > 0)
    }

    fn skip_bom(&mut self) -> io::Result<()> {
        let bom = self.encoding.bom();
        while self.buf.len() < bom.len() && self.fill()? {}
        if !bom.is_empty() && self.buf.starts_with(bom) {
            self.start = bom.len();
            self.offset += bom.len() as u64;
        }
        self.at_start = false;
        Ok(())
    }

    /// The record from `start` to `end` (exclusive of the newline unit at
    /// `end`, if any), moving past `next`.
    fn take(&mut self, end: usize, next: usize, newlines: u64) -> RawRecord {
        let unit = self.encoding.unit();
        let mut stop = end;
        if stop >= self.start + unit && self.encoding.unit_at(&self.buf, stop - unit) == 0x0D {
            stop -= unit;
        }
        let rec = RawRecord {
            line: self.line,
            offset: self.offset,
            bytes: self.buf[self.start..stop].to_vec(),
        };
        self.offset += (next - self.start) as u64;
        self.line += newlines;
        self.start = next;
        rec
    }

    fn next_record(&mut self) -> Result<Option<RawRecord>, ReadError> {
        if self.at_start {
            self.skip_bom()?;
        }
        let unit = self.encoding.unit();
        let mut i = self.start;
        let mut state = Scan::FieldStart;
        let mut newlines = 0u64;
        loop {
            while i + unit <= self.buf.len() {
                let (next, act) = state.step(self.class(self.encoding.unit_at(&self.buf, i)));
                if act == Act::EndRecord {
                    return Ok(Some(self.take(i, i + unit, newlines + 1)));
                }
                if act == Act::Keep && self.encoding.unit_at(&self.buf, i) == 0x0A {
                    newlines += 1;
                }
                state = next;
                i += unit;
            }
            if i - self.start > self.max {
                return Err(ReadError::RecordTooLong {
                    line: self.line,
                    offset: self.offset,
                });
            }
            if self.eof || !self.fill_keeping(&mut i)? {
                self.eof = true;
                if self.start == self.buf.len() {
                    return Ok(None);
                }
                let end = self.buf.len();
                return Ok(Some(self.take(end, end, newlines)));
            }
        }
    }

    /// [`Self::fill`], keeping the scan position `i` on the same byte.
    fn fill_keeping(&mut self, i: &mut usize) -> io::Result<bool> {
        let start = self.start;
        let more = self.fill()?;
        *i -= start;
        Ok(more)
    }
}

impl<R: Read> Iterator for Records<R> {
    type Item = Result<RawRecord, ReadError>;

    fn next(&mut self) -> Option<Self::Item> {
        self.next_record().transpose()
    }
}

/// The record that starts at `offset` of a file held in `raw` (or of any
/// prefix of it that holds the record), for "ver en el archivo original":
/// its line is 1 plus the newlines before it, as [`Records`] counts.
/// `None` past the end or off a code unit's boundary.
pub fn line_at(raw: &[u8], offset: u64, layout: &Layout) -> Option<RawRecord> {
    let enc = layout.encoding.value;
    let unit = enc.unit();
    let at = usize::try_from(offset).ok()?;
    let bom = if raw.starts_with(enc.bom()) {
        enc.bom().len()
    } else {
        0
    };
    if at >= raw.len() || at < bom || (at - bom) % unit != 0 {
        return None;
    }
    let newlines = (bom..at)
        .step_by(unit)
        .filter(|i| i + unit <= at && enc.unit_at(raw, *i) == 0x0A)
        .count() as u64;
    Records::at(&raw[at..], layout, offset, 1 + newlines)
        .next()?
        .ok()
}

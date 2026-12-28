//! A file's encoding (decision 0114, point 7): the BOM when there is one;
//! valid UTF-8; else Windows-1252 (a superset of Latin-1's printables, what
//! a Colombian entity's Windows tools write).

use serde::{Deserialize, Serialize};

use crate::layout::{Item, Origin};

/// The encodings a file may come in, written by their IANA charset names
/// (amendment of 2026-12-27: machine-readable values in the standard's
/// words); the earlier snake-case names are still read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Encoding {
    /// UTF-8, with or without its byte order mark (read and left out
    /// when there is one). `UTF-8-BOM` and `utf8_bom`, the names of a time
    /// when the mark was an encoding of its own (no IANA name), still read
    /// as this.
    #[serde(
        rename = "UTF-8",
        alias = "utf8",
        alias = "utf-8",
        alias = "UTF-8-BOM",
        alias = "utf8_bom"
    )]
    Utf8,
    /// UTF-16 little endian, with its BOM.
    #[serde(rename = "UTF-16LE", alias = "utf16_le")]
    Utf16Le,
    /// UTF-16 big endian, with its BOM.
    #[serde(rename = "UTF-16BE", alias = "utf16_be")]
    Utf16Be,
    #[serde(rename = "windows-1252", alias = "windows1252")]
    Windows1252,
    /// ISO-8859-1 (Latin-1): each byte its own character, U+0000 to U+00FF
    /// (amendment of 2026-12-27, ruling 1). Never guessed: a person says it
    /// (Windows-1252 reads the same but for 0x80–0x9F).
    #[serde(rename = "ISO-8859-1", alias = "latin1", alias = "iso-8859-1")]
    Latin1,
}

const BOM_UTF8: &[u8] = &[0xEF, 0xBB, 0xBF];
const BOM_UTF16LE: &[u8] = &[0xFF, 0xFE];
const BOM_UTF16BE: &[u8] = &[0xFE, 0xFF];

impl Encoding {
    /// The byte order mark a file of this encoding may start with.
    pub fn bom(self) -> &'static [u8] {
        match self {
            Self::Utf8 => BOM_UTF8,
            Self::Utf16Le => BOM_UTF16LE,
            Self::Utf16Be => BOM_UTF16BE,
            Self::Windows1252 | Self::Latin1 => &[],
        }
    }

    /// Bytes per code unit: 2 for UTF-16, else 1.
    pub fn unit(self) -> usize {
        match self {
            Self::Utf16Le | Self::Utf16Be => 2,
            _ => 1,
        }
    }

    /// The code unit at `i` (`unit()` bytes), as a number.
    pub(crate) fn unit_at(self, bytes: &[u8], i: usize) -> u16 {
        match self {
            Self::Utf16Le => u16::from_le_bytes([bytes[i], bytes[i + 1]]),
            Self::Utf16Be => u16::from_be_bytes([bytes[i], bytes[i + 1]]),
            _ => u16::from(bytes[i]),
        }
    }

    /// One record's bytes (no BOM) as text; `None` when they are not text
    /// in this encoding (never a replacement character).
    pub fn decode(self, bytes: &[u8]) -> Option<String> {
        let e = match self {
            Self::Utf8 => return std::str::from_utf8(bytes).ok().map(str::to_owned),
            Self::Utf16Le => encoding_rs::UTF_16LE,
            Self::Utf16Be => encoding_rs::UTF_16BE,
            Self::Windows1252 => encoding_rs::WINDOWS_1252,
            Self::Latin1 => return Some(bytes.iter().map(|&b| char::from(b)).collect()),
        };
        e.decode_without_bom_handling_and_without_replacement(bytes)
            .map(|c| c.into_owned())
    }

    /// Text as this encoding writes it (no BOM); `None` when a character
    /// has no place in it (Windows-1252 holds 251 characters).
    pub fn encode(self, text: &str) -> Option<Vec<u8>> {
        match self {
            Self::Utf8 => Some(text.as_bytes().to_vec()),
            Self::Utf16Le => Some(text.encode_utf16().flat_map(u16::to_le_bytes).collect()),
            Self::Utf16Be => Some(text.encode_utf16().flat_map(u16::to_be_bytes).collect()),
            Self::Windows1252 => {
                let (b, _, errors) = encoding_rs::WINDOWS_1252.encode(text);
                (!errors).then(|| b.into_owned())
            }
            Self::Latin1 => text
                .chars()
                .map(|c| u8::try_from(u32::from(c)).ok())
                .collect(),
        }
    }

    /// Whether a file saved in `self` may be read as `other` says without
    /// changing a character: UTF-8 with or without its BOM; Windows-1252
    /// and plain ASCII (which reads the same as both).
    pub(crate) fn admits(self, other: Encoding, ascii_only: bool) -> bool {
        use Encoding::*;
        match (self, other) {
            (Utf8, Utf8) => true,
            (Windows1252, Windows1252) => true,
            // Latin-1 reads every byte; a single-byte file is detected as
            // Windows-1252, never as Latin-1.
            (Latin1, Windows1252 | Latin1) => true,
            (Windows1252 | Latin1, Utf8) => ascii_only,
            (a, b) => a == b,
        }
    }
}

/// The encoding of a file from its first bytes, with how sure it is. A
/// full sample ([`crate::SAMPLE_BYTES`] or more) may end in the middle of a
/// character: valid UTF-8 up to there is still UTF-8; a shorter sample is
/// the whole file, and a cut character means it is not UTF-8. Plain ASCII is UTF-8 at 90 % (Windows-1252 reads it the
/// same; a later file may tell).
pub fn encoding(sample: &[u8]) -> Item<Encoding> {
    let sure = |value, confidence| Item {
        value,
        origin: Origin::Detected { confidence },
    };
    if sample.starts_with(BOM_UTF8) {
        return sure(Encoding::Utf8, 100);
    }
    if sample.starts_with(BOM_UTF16LE) {
        return sure(Encoding::Utf16Le, 100);
    }
    if sample.starts_with(BOM_UTF16BE) {
        return sure(Encoding::Utf16Be, 100);
    }
    match std::str::from_utf8(sample) {
        Ok(_) if sample.is_ascii() => sure(Encoding::Utf8, 90),
        Ok(_) => sure(Encoding::Utf8, 100),
        Err(e) if e.error_len().is_none() && sample.len() >= crate::SAMPLE_BYTES => {
            let ascii = sample[..e.valid_up_to()].is_ascii();
            sure(Encoding::Utf8, if ascii { 90 } else { 100 })
        }
        Err(_) => sure(Encoding::Windows1252, 80),
    }
}

/// A sample's text under `enc`: BOM left out, a character cut at the
/// sample's end dropped. `None` when the bytes are not that encoding.
pub(crate) fn sample_text(sample: &[u8], enc: Encoding) -> Option<String> {
    let body = sample.strip_prefix(enc.bom()).unwrap_or(sample);
    let body = match enc {
        Encoding::Utf8 => match std::str::from_utf8(body) {
            Err(e) if e.error_len().is_none() => &body[..e.valid_up_to()],
            _ => body,
        },
        Encoding::Utf16Le | Encoding::Utf16Be => {
            let even = &body[..body.len() & !1];
            // A high surrogate cut from its pair at the end.
            let last = even.len().checked_sub(2).map(|i| enc.unit_at(even, i));
            match last {
                Some(u) if (0xD800..0xDC00).contains(&u) => &even[..even.len() - 2],
                _ => even,
            }
        }
        Encoding::Windows1252 | Encoding::Latin1 => body,
    };
    enc.decode(body)
}

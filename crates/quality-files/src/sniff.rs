//! What a landed file is by its first bytes (decision 0114, point 3):
//! delimited text is read; a spreadsheet, Parquet, an archive or any other
//! binary is refused at landing, named, whatever its extension says.

use serde::{Deserialize, Serialize};

/// How much of a file [`binary_format`] looks at (64 KiB): enough for a
/// workbook's first entries' names.
pub const SNIFF_BYTES: usize = 64 * 1024;

/// A format the platform does not read (yet).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BinaryFormat {
    /// Excel 2007+ (`.xlsx`, `.xlsm`): a ZIP holding `xl/`.
    Xlsx,
    /// Excel 97–2003 (`.xls`): an OLE2 compound file.
    Xls,
    /// OpenDocument spreadsheet (`.ods`).
    Ods,
    Parquet,
    /// Any other ZIP archive.
    Zip,
    Gzip,
    SevenZip,
    Rar,
    Pdf,
    /// Not text: NUL bytes in a file with no UTF-16 BOM.
    Binary,
}

impl BinaryFormat {
    /// Every format, for the texts' completeness test.
    pub const ALL: [Self; 10] = [
        Self::Xlsx,
        Self::Xls,
        Self::Ods,
        Self::Parquet,
        Self::Zip,
        Self::Gzip,
        Self::SevenZip,
        Self::Rar,
        Self::Pdf,
        Self::Binary,
    ];

    /// Whether the platform reads it: a workbook (see [`crate::sheet`]).
    pub fn is_workbook(self) -> bool {
        matches!(self, Self::Xlsx | Self::Xls | Self::Ods)
    }

    /// The snake_case code the API and texts use.
    pub fn code(self) -> &'static str {
        match self {
            Self::Xlsx => "xlsx",
            Self::Xls => "xls",
            Self::Ods => "ods",
            Self::Parquet => "parquet",
            Self::Zip => "zip",
            Self::Gzip => "gzip",
            Self::SevenZip => "7z",
            Self::Rar => "rar",
            Self::Pdf => "pdf",
            Self::Binary => "binary",
        }
    }
}

fn holds(head: &[u8], needle: &[u8]) -> bool {
    head.windows(needle.len()).any(|w| w == needle)
}

/// What files sources read, as a refusal lists it: delimited text and
/// workbooks.
pub const ACCEPTED: [&str; 6] = ["csv", "tsv", "txt", "xlsx", "xls", "ods"];

/// The format of a file whose first bytes are `head` (up to
/// [`SNIFF_BYTES`]), when it is not text the platform reads; `None` for
/// text (an empty file included: it is a file with no rows).
pub fn binary_format(head: &[u8]) -> Option<BinaryFormat> {
    let head = &head[..head.len().min(SNIFF_BYTES)];
    let starts = |m: &[u8]| head.starts_with(m);
    if starts(b"PK\x03\x04") || starts(b"PK\x05\x06") || starts(b"PK\x07\x08") {
        return Some(if holds(head, b"opendocument.spreadsheet") {
            BinaryFormat::Ods
        } else if holds(head, b"xl/") || holds(head, b"[Content_Types].xml") {
            BinaryFormat::Xlsx
        } else {
            BinaryFormat::Zip
        });
    }
    let found = [
        (&b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1"[..], BinaryFormat::Xls),
        (b"PAR1", BinaryFormat::Parquet),
        (b"\x1F\x8B", BinaryFormat::Gzip),
        (b"7z\xBC\xAF\x27\x1C", BinaryFormat::SevenZip),
        (b"Rar!\x1A\x07", BinaryFormat::Rar),
        (b"%PDF-", BinaryFormat::Pdf),
    ]
    .into_iter()
    .find(|(m, _)| starts(m))
    .map(|(_, f)| f);
    if found.is_some() {
        return found;
    }
    let utf16 = starts(b"\xFF\xFE") || starts(b"\xFE\xFF");
    (!utf16 && head.contains(&0)).then_some(BinaryFormat::Binary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spreadsheets_and_binaries_are_named_by_content() {
        let zip = |names: &[u8]| [b"PK\x03\x04\x14\x00".as_slice(), names].concat();
        assert_eq!(
            binary_format(&zip(b"[Content_Types].xml...xl/workbook.xml")),
            Some(BinaryFormat::Xlsx)
        );
        assert_eq!(
            binary_format(&zip(
                b"mimetypeapplication/vnd.oasis.opendocument.spreadsheet"
            )),
            Some(BinaryFormat::Ods)
        );
        assert_eq!(binary_format(&zip(b"datos.csv")), Some(BinaryFormat::Zip));
        assert_eq!(
            binary_format(b"PAR1\x15\x04\x15"),
            Some(BinaryFormat::Parquet)
        );
        assert_eq!(
            binary_format(b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1\0\0"),
            Some(BinaryFormat::Xls)
        );
        assert_eq!(binary_format(b"%PDF-1.7\n"), Some(BinaryFormat::Pdf));
        assert_eq!(binary_format(b"a,b\n1,\x002\n"), Some(BinaryFormat::Binary));
    }

    #[test]
    fn text_is_not_refused() {
        for text in [
            &b""[..],
            b"a;b\r\n1;2\r\n",
            b"\xEF\xBB\xBFa,b\n",
            b"\xFF\xFEa\0,\0b\0\n\0",
            b"Pe\xF1a;Bogot\xE1\n",
            b"PARQUE;PK\n",
        ] {
            assert_eq!(binary_format(text), None, "{text:?}");
        }
    }
}

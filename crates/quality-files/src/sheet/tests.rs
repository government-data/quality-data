use super::*;
use crate::types::{ColumnType, DateFormat, Value};

const XLSX: &[u8] = include_bytes!("../../tests/fixtures/libro.xlsx");
const ODS: &[u8] = include_bytes!("../../tests/fixtures/libro.ods");
const INFLATED: &[u8] = include_bytes!("../../tests/fixtures/inflado.zip");

fn file(sheet: &str) -> FileRef {
    FileRef {
        name: "libro.xlsx".into(),
        sha256: "0".repeat(64),
        sheet: Some(sheet.into()),
    }
}

#[test]
fn a_workbook_lists_its_sheets_in_order() {
    assert!(is_workbook(XLSX) && is_workbook(ODS));
    assert!(!is_workbook(b"a;b\n1;2\n"));
    let names: Vec<(String, usize)> = sheets(XLSX)
        .unwrap()
        .into_iter()
        .map(|s| (s.name, s.rows))
        .collect();
    assert_eq!(
        names,
        [
            ("clientes".into(), 4),
            ("reporte".into(), 5),
            ("calculos".into(), 3),
            ("vacia".into(), 0)
        ]
    );
    assert_eq!(read(XLSX, "no existe").unwrap(), None);
}

#[test]
fn a_sheet_is_detected_as_a_text_file_with_its_dates_and_numbers() {
    let sheet = read(XLSX, "clientes").unwrap().unwrap();
    let l = detect(&sheet, SheetHints::default()).unwrap();
    assert_eq!(l.sheet(), Some("clientes"));
    assert!(l.header.value);
    assert_eq!(l.names(), ["documento", "nombre", "nacimiento", "ingresos"]);
    assert_eq!(l.columns[0].ty.value, ColumnType::Integer);
    // The serials in a date's format are dates; "no es fecha" makes the
    // column mostly dates, mixed.
    assert_eq!(sheet.rows[1][2], Cell::Value("1990-05-17".into()));
    assert_eq!(sheet.rows[2][2], Cell::Value("1985-01-02".into()));
    assert_eq!(sheet.rows[1][3], Cell::Value("1500.5".into()));
    assert_eq!(sheet.rows[2][3], Cell::Value("2000".into()));
    assert!(matches!(
        l.columns[3].ty.value,
        ColumnType::Decimal { point: '.', .. }
    ));
    assert!(detect(
        &read(XLSX, "vacia").unwrap().unwrap(),
        SheetHints::default()
    )
    .is_err());
}

#[test]
fn a_title_above_the_table_moves_its_start() {
    let sheet = read(XLSX, "reporte").unwrap().unwrap();
    let l = detect(&sheet, SheetHints::default()).unwrap();
    let Format::Sheet { first_row, .. } = &l.format else {
        panic!("a sheet")
    };
    assert_eq!(first_row.value, 4);
    assert_eq!(l.names(), ["codigo", "valor"]);
    let plan = check(&l, Some(&sheet)).unwrap();
    let f = file("reporte");
    let rows: Vec<Outcome> = convert(&sheet, &l, &plan, &f).collect();
    assert_eq!(rows.len(), 2);
    let Outcome::Loaded(r) = &rows[0] else {
        panic!("loaded")
    };
    assert_eq!(r.values, [Value::Integer(1), Value::Integer(10)]);
    assert_eq!(
        (r.at.line, r.at.offset, r.at.sheet.as_deref()),
        (5, None, Some("reporte"))
    );
    // Said by a person: the table starts at row 1, no header.
    let said = detect(
        &sheet,
        SheetHints {
            first_row: Some(1),
            header: Some(false),
        },
    )
    .unwrap();
    assert!(!said.header.value);
}

#[test]
fn a_formula_without_its_value_is_a_reject() {
    let sheet = read(XLSX, "calculos").unwrap().unwrap();
    assert_eq!(sheet.rows[1][1], Cell::NoValue);
    let l = detect(&sheet, SheetHints::default()).unwrap();
    let plan = check(&l, Some(&sheet)).unwrap();
    let f = file("calculos");
    let mut conv = convert(&sheet, &l, &plan, &f);
    let out: Vec<Outcome> = conv.by_ref().collect();
    assert_eq!(conv.tally().rejected, 2);
    let Outcome::Rejected(r) = &out[0] else {
        panic!("a reject")
    };
    assert_eq!(
        (r.reason, r.column.as_deref()),
        (RejectReason::FormulaWithoutValue, Some("iva"))
    );
    assert_eq!(r.at.line, 2);
}

#[test]
fn a_later_workbook_without_the_sheet_fails_typed() {
    let sheet = read(XLSX, "clientes").unwrap().unwrap();
    let l = detect(&sheet, SheetHints::default()).unwrap();
    assert_eq!(check(&l, None).unwrap_err().code, LayoutCode::SheetGone);
    let other = read(XLSX, "reporte").unwrap().unwrap();
    assert_eq!(
        check(&l, Some(&other)).unwrap_err().code,
        LayoutCode::LayoutMismatch
    );
    let f = file("clientes");
    let plan = check(&l, Some(&sheet)).unwrap();
    let mut conv = convert(&sheet, &l, &plan, &f);
    let out: Vec<Outcome> = conv.by_ref().collect();
    assert_eq!(
        (conv.tally().read, conv.tally().loaded),
        (3, out.len() as u64 - conv.tally().rejected)
    );
}

#[test]
fn an_ods_sheet_reads_its_dates() {
    let sheet = read(ODS, "datos").unwrap().unwrap();
    let l = detect(&sheet, SheetHints::default()).unwrap();
    assert_eq!(l.names(), ["codigo", "fecha"]);
    assert_eq!(
        l.columns[1].ty.value,
        ColumnType::Date {
            format: DateFormat::Iso
        }
    );
}

#[test]
fn a_zip_that_inflates_past_the_cap_is_refused_before_reading() {
    assert_eq!(guard_under(INFLATED, 1024), Err(LayoutCode::FileLimits));
    assert_eq!(guard_under(INFLATED, 1 << 20), Ok(()));
    assert_eq!(
        sheets(b"PK\x03\x04 not a zip"),
        Err(LayoutCode::FileUnreadable)
    );
}

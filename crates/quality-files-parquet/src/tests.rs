use arrow_array::{Array, Date32Array, Decimal128Array, Int64Array, StringArray};
use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;

use super::*;

/// Windows-1252 (`ó`), `;`, decimal comma, `dd/mm/yyyy`, two bad rows.
fn sample() -> Vec<u8> {
    let mut t = b"documento;nombre;valor;fecha\r\n".to_vec();
    for i in 1..=20 {
        t.extend_from_slice(format!("{i};Ram").as_bytes());
        t.push(0xF3);
        t.extend_from_slice(format!("n;{i},5;0{}/12/2026\r\n", 1 + i % 9).as_bytes());
    }
    t.extend_from_slice(b"21;Ana;no-es-numero;01/12/2026\r\n");
    t.extend_from_slice(b"22;Luis;3,5\r\n");
    t
}

fn read(bytes: Vec<u8>) -> Vec<RecordBatch> {
    ParquetRecordBatchReaderBuilder::try_new(bytes::Bytes::from(bytes))
        .unwrap()
        .build()
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

#[test]
fn rows_are_typed_with_their_provenance_and_rejects_keep_the_cell() {
    let raw = sample();
    // Guessed from the clean part, as from a first, clean delivery.
    let clean = &raw[..raw.len() - 50];
    let layout = quality_files::detect(clean).unwrap();
    let plan = quality_files::check(&layout, &raw).unwrap();
    let names: Vec<String> = ["documento", "nombre", "valor", "fecha"]
        .map(String::from)
        .to_vec();
    let file = FileRef {
        name: "movs_20261220.csv".into(),
        sha256: "ab".repeat(32),
        sheet: None,
    };
    let (mut data, mut rejects) = (Vec::new(), Vec::new());
    let done = to_parquet(
        raw.as_slice(),
        &layout,
        &plan,
        &file,
        &names,
        &mut data,
        &mut rejects,
    )
    .unwrap();
    let tally = &done.tally;
    assert_eq!((tally.read, tally.loaded, tally.rejected), (22, 20, 2));
    let by: Vec<_> = done
        .rejects
        .iter()
        .map(|((c, r), n)| (c.as_deref(), *r, *n))
        .collect();
    assert_eq!(
        by,
        [
            (None, "row_field_count", 1),
            (Some("valor"), "value_not_decimal", 1)
        ]
    );

    let batches = read(data);
    let b = &batches[0];
    assert_eq!(b.num_rows(), 20);
    let doc = b.column(0).as_any().downcast_ref::<Int64Array>().unwrap();
    assert_eq!(doc.value(0), 1);
    let name = b.column(1).as_any().downcast_ref::<StringArray>().unwrap();
    assert_eq!(name.value(0), "Ramón");
    let valor = b
        .column(2)
        .as_any()
        .downcast_ref::<Decimal128Array>()
        .unwrap();
    assert_eq!(valor.value_as_string(0), "1.5");
    let fecha = b.column(3).as_any().downcast_ref::<Date32Array>().unwrap();
    assert!(fecha.value(0) > 20_000);
    let f = b.column(4).as_any().downcast_ref::<StringArray>().unwrap();
    assert_eq!(f.value(0), format!("{}/movs_20261220.csv", "ab".repeat(32)));
    let line = b.column(6).as_any().downcast_ref::<Int64Array>().unwrap();
    assert_eq!(line.value(0), 2, "the header is line 1");

    let r = &read(rejects)[0];
    assert_eq!(r.num_rows(), 2);
    let valor = r.column(2).as_any().downcast_ref::<StringArray>().unwrap();
    assert_eq!(valor.value(0), "no-es-numero");
    assert!(
        r.column(1).is_null(0),
        "only the failing cell keeps its text"
    );
    let column = r.column(8).as_any().downcast_ref::<StringArray>().unwrap();
    let reason = r.column(9).as_any().downcast_ref::<StringArray>().unwrap();
    assert_eq!(
        (column.value(0), reason.value(0)),
        ("valor", "value_not_decimal")
    );
    assert!(column.is_null(1), "a row-wide reason names no column");
    assert_eq!(reason.value(1), "row_field_count");
    assert!((0..4).all(|c| r.column(c).is_null(1)), "and keeps no text");
    let line = r.column(6).as_any().downcast_ref::<Int64Array>().unwrap();
    assert_eq!((line.value(0), line.value(1)), (22, 23));
}

#[test]
fn a_sheet_converts_with_its_sheet_and_row() {
    let xlsx = include_bytes!("../../quality-files/tests/fixtures/libro.xlsx");
    let sheet = quality_files::sheet::read(xlsx, "calculos")
        .unwrap()
        .unwrap();
    let layout = quality_files::sheet::detect(&sheet, Default::default()).unwrap();
    let plan = quality_files::sheet::check(&layout, Some(&sheet)).unwrap();
    let names: Vec<String> = ["base", "iva"].map(String::from).to_vec();
    let file = FileRef {
        name: "libro.xlsx".into(),
        sha256: "cd".repeat(32),
        sheet: Some("calculos".into()),
    };
    let (mut data, mut rejects) = (Vec::new(), Vec::new());
    let done = sheet_to_parquet(
        &[(sheet, plan)],
        &layout,
        &file,
        &names,
        &mut data,
        &mut rejects,
    )
    .unwrap();
    assert_eq!((done.tally.read, done.tally.rejected), (2, 2));
    let r = read(rejects);
    let col = |n: &str| r[0].column_by_name(n).unwrap().clone();
    let sheet_col = col("_sheet");
    let sheets = sheet_col.as_any().downcast_ref::<StringArray>().unwrap();
    assert_eq!(sheets.value(0), "calculos");
    let reasons = col("_reason");
    let reasons = reasons.as_any().downcast_ref::<StringArray>().unwrap();
    assert_eq!(reasons.value(0), "formula_without_value");
    let lines = col("_line");
    let lines = lines.as_any().downcast_ref::<Int64Array>().unwrap();
    assert_eq!(lines.value(0), 2);
    assert!(col("_offset").is_null(0));
}

/// Two sheets of the same columns into one table, each row's sheet both
/// its `_sheet` and, through a `map` step, a constant column of its own
/// (decision 0114, amendment of 2026-12-27, ruling 6).
#[test]
fn two_sheets_one_table_with_a_constant_per_sheet() {
    use quality_files::sheet::{Cell, Sheet};
    let sheet = |name: &str, rows: &[[&str; 2]]| Sheet {
        name: name.into(),
        rows: std::iter::once(["codigo", "valor"])
            .chain(rows.iter().copied())
            .map(|r| r.iter().map(|c| Cell::Value((*c).into())).collect())
            .collect(),
    };
    let activos = sheet("Activos", &[["A1", "10"], ["A2", "20"]]);
    let inactivos = sheet("Inactivos", &[["B1", "5"]]);
    let mut layout = quality_files::sheet::detect(&activos, Default::default()).unwrap();
    if let quality_files::Format::Sheet { also, .. } = &mut layout.format {
        also.push("Inactivos".into());
    }
    let mut estado = quality_files::Column::new(
        "estado",
        quality_files::Item::detected(ColumnType::TEXT, 100),
    );
    estado.from = quality_files::ColumnFrom::Part;
    estado.steps = vec![quality_files::Step::Map {
        values: [("Activos", "A"), ("Inactivos", "I")]
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .into(),
        default: None,
    }];
    layout.columns.push(estado);
    let plans: Vec<_> = [activos, inactivos]
        .into_iter()
        .map(|s| {
            let p = quality_files::sheet::check(&layout, Some(&s)).unwrap();
            (s, p)
        })
        .collect();
    let names: Vec<String> = ["codigo", "valor", "estado"].map(String::from).to_vec();
    let file = FileRef {
        name: "libro.xlsx".into(),
        sha256: "cd".repeat(32),
        sheet: None,
    };
    let (mut data, mut rejects) = (Vec::new(), Vec::new());
    let done = sheet_to_parquet(&plans, &layout, &file, &names, &mut data, &mut rejects).unwrap();
    assert_eq!((done.tally.read, done.tally.loaded), (3, 3));
    let d = read(data);
    let col = |n: &str| d[0].column_by_name(n).unwrap().clone();
    let estado = col("estado");
    let estado = estado.as_any().downcast_ref::<StringArray>().unwrap();
    assert_eq!(
        (estado.value(0), estado.value(1), estado.value(2)),
        ("A", "A", "I")
    );
    let sheets = col("_sheet");
    let sheets = sheets.as_any().downcast_ref::<StringArray>().unwrap();
    assert_eq!(sheets.value(2), "Inactivos");
}

//! Examples with synthetic files as an entity's tools write them.

use quality_files::{
    check, convert, detect, file_date, files_for_cut, files_read, line_at, Arrived, ColumnType,
    DateFormat, Encoding, FileRef, LayoutCode, LoadStrategy, Loaded, NamePattern, Outcome,
    RejectReason, Value,
};

/// A Windows-1252 export: `;`, CRLF, header, decimal comma (some grouped
/// in thousands), dd/mm/yyyy, document numbers with leading zeros, and two
/// bad rows among 61.
fn clientes() -> Vec<u8> {
    let text = "TipoDoc;NumDoc;Nombre;FechaNac;Saldo;Ciudad\r\n\
                CC;0012345;José Peña;05/03/1980;1.234.567,89;Bogotá\r\n\
                CC;0098765;María Muñoz;31/12/1975;-15,50;Medellín\r\n\
                NIT;0800123;Distribuciones Ñandú S.A.S.;01/01/2001;0,00;Cali\r\n\
                CE;0000042;Ana Gómez;29/02/2000;12,30;Pasto\r\n\
                CC;0011111;Luis Díaz;31/02/1990;10,00;Neiva\r\n\
                CC;0022222;Rosa Ríos;15/06/1985;diez;Tunja\r\n\
                CC;0033333;Iván Pérez;15/06/1985;5,00\r\n\
                CC;0044444;Sofía León;20/10/1999;7,25;Ibagué\r\n\
                CC;0055555;Eva Ruiz;21/10/1999;8,25;Cúcuta\r\n\
                CC;0066666;Pío Gil;22/10/1999;9,25;Popayán\r\n\
                CC;0077777;Teo Paz;23/10/1999;3,00;Quibdó\r\n";
    let more: String = (0..50)
        .map(|i| {
            format!(
                "TI;{:07};Niño {i};{:02}/01/2010;{i},5;Tumaco\r\n",
                100 + i,
                1 + i % 28
            )
        })
        .collect();
    Encoding::Windows1252
        .encode(&format!("{text}{more}"))
        .unwrap()
}

fn file() -> FileRef {
    FileRef {
        name: "clientes_2026-12-20.csv".into(),
        sha256: "e3b0".into(),
        sheet: None,
    }
}

#[test]
fn a_windows_1252_export_is_detected() {
    let l = detect(&clientes()).unwrap();
    assert_eq!(l.encoding.value, Encoding::Windows1252);
    assert_eq!(l.delimiters(), (Some(';'), Some('"')));
    assert!(l.header.value);
    assert_eq!(
        l.names(),
        ["TipoDoc", "NumDoc", "Nombre", "FechaNac", "Saldo", "Ciudad"]
    );
    let types: Vec<ColumnType> = l.columns.iter().map(|c| c.ty.value.clone()).collect();
    assert_eq!(
        types[1],
        ColumnType::TEXT,
        "leading zeros keep codes as text"
    );
    assert_eq!(
        types[3],
        ColumnType::date(DateFormat::Dmy),
        "one bad date of 61 is a reject"
    );
    assert_eq!(
        types[4],
        ColumnType::decimal(',', Some('.'), 2),
        "one word of 61 is a reject"
    );
    assert!(!l.confirmed());
    let listing = l.listing();
    assert_eq!(listing[3], ("FechaNac".into(), "date".into()));
    assert_eq!(listing[4], ("Saldo".into(), "decimal(38,2)".into()));
}

#[test]
fn bad_rows_are_rejects_and_the_rest_loads() {
    let raw = clientes();
    let mut l = detect(&raw).unwrap();
    l.confirm_all("ana@entidad", "2026-12-20T10:00:00Z");
    assert!(l.confirmed());
    let plan = check(&l, &raw).unwrap();
    let f = file();
    let mut conv = convert(raw.as_slice(), &l, &plan, &f);
    let out: Vec<Outcome> = conv.by_ref().map(Result::unwrap).collect();
    let t = conv.tally();
    assert_eq!((t.read, t.loaded, t.rejected), (61, 58, 3));
    let Outcome::Loaded(first) = &out[0] else {
        panic!("{:?}", out[0])
    };
    assert_eq!(first.values[2], Value::Text("José Peña".into()));
    assert_eq!(
        first.values[4],
        Value::Decimal {
            unscaled: 123_456_789,
            scale: 2
        }
    );
    assert_eq!((first.at.line, first.at.offset), (2, Some(45)));
    let rejects: Vec<(u64, Option<String>, RejectReason, String)> = out
        .iter()
        .filter_map(|o| match o {
            Outcome::Rejected(r) => Some((r.at.line, r.column.clone(), r.reason, r.text.clone())),
            Outcome::Loaded(_) => None,
        })
        .collect();
    assert_eq!(
        rejects[0],
        (
            6,
            Some("FechaNac".into()),
            RejectReason::ValueNotDate,
            "31/02/1990".into()
        )
    );
    assert_eq!(
        rejects[1],
        (
            7,
            Some("Saldo".into()),
            RejectReason::ValueNotDecimal,
            "diez".into()
        )
    );
    assert_eq!(
        (rejects[2].0, rejects[2].2),
        (8, RejectReason::RowFieldCount)
    );
    // Back to the original line.
    let Outcome::Rejected(r) = &out[4] else {
        panic!()
    };
    let rec = line_at(&raw, r.at.offset.unwrap(), &l).unwrap();
    let text = Encoding::Windows1252.decode(&rec.bytes).unwrap();
    assert_eq!(text, "CC;0011111;Luis Díaz;31/02/1990;10,00;Neiva");
}

#[test]
fn a_later_file_is_checked_against_the_layout() {
    let raw = clientes();
    let l = detect(&raw).unwrap();
    let as_cp = |s: &str| Encoding::Windows1252.encode(s).unwrap();
    // A new column: allowed and listed.
    let wider = as_cp("TipoDoc;NumDoc;Nombre;Correo;FechaNac;Saldo;Ciudad\r\nCC;01;Ana;a@b.co;01/01/2000;1,00;Cali\r\n");
    let plan = check(&l, &wider).unwrap();
    assert_eq!(plan.positions, [0, 1, 2, 4, 5, 6]);
    assert_eq!(plan.new_columns, ["Correo"]);
    // A column gone.
    let gone = as_cp("TipoDoc;NumDoc;Nombre;FechaNac;Ciudad\r\nCC;01;Ana;01/01/2000;Cali\r\n");
    let err = check(&l, &gone).unwrap_err();
    assert_eq!(
        (err.code, err.columns),
        (LayoutCode::SourceColumnGone, vec!["Saldo".to_owned()])
    );
    // Another separator.
    let commas = as_cp(
        "TipoDoc,NumDoc,Nombre,FechaNac,Saldo,Ciudad\r\nCC,01,Ana,01/01/2000,\"1,00\",Cali\r\n",
    );
    let err = check(&l, &commas).unwrap_err();
    assert_eq!(
        (err.code, err.item),
        (LayoutCode::LayoutMismatch, Some("separator"))
    );
    // Saved as UTF-8 by someone's editor.
    let utf8 =
        "TipoDoc;NumDoc;Nombre;FechaNac;Saldo;Ciudad\r\nCC;01;Peña;01/01/2000;1,00;Bogotá\r\n";
    let err = check(&l, utf8.as_bytes()).unwrap_err();
    assert_eq!(
        (err.code, err.item),
        (LayoutCode::LayoutMismatch, Some("encoding"))
    );
    // Plain ASCII reads the same in Windows-1252.
    assert!(check(
        &l,
        b"TipoDoc;NumDoc;Nombre;FechaNac;Saldo;Ciudad\r\nCC;01;Ana;01/01/2000;1,00;Cali\r\n"
    )
    .is_ok());
    // An empty file (no byte, or a BOM and blank lines) loads no row.
    for empty in [&b""[..], b"\xEF\xBB\xBF", b"\r\n\r\n"] {
        let plan = check(&l, empty).expect("an empty file matches");
        let f = file();
        let mut conv = convert(empty, &l, &plan, &f);
        assert!(conv.by_ref().next().is_none());
        assert_eq!((conv.tally().read, conv.tally().loaded), (0, 0));
    }
    // A header with no rows below matches too.
    let only = b"TipoDoc;NumDoc;Nombre;FechaNac;Saldo;Ciudad\r\n";
    let plan = check(&l, only).expect("a header alone matches");
    let f = file();
    assert!(convert(&only[..], &l, &plan, &f).next().is_none());
}

#[test]
fn a_headerless_file_changes_width() {
    let raw = b"1\tAna\t05/03/1980\t10\n2\tLuis\t06/03/1980\t11\n3\tEva\t07/03/1980\t12\n";
    let l = detect(raw).unwrap();
    assert!(!l.header.value);
    assert_eq!(l.names(), ["col_1", "col_2", "col_3", "col_4"]);
    let err = check(&l, b"1\tAna\t05/03/1980\n2\tLuis\t06/03/1980\n").unwrap_err();
    assert_eq!(err.code, LayoutCode::FileWidthChanged);
    let err = check(
        &l,
        b"id\tnombre\tfecha\tn\n1\tAna\t05/03/1980\t10\n2\tLuis\t06/03/1980\t11\n",
    )
    .unwrap_err();
    assert_eq!(
        (err.code, err.item),
        (LayoutCode::LayoutMismatch, Some("header"))
    );
}

#[test]
fn utf16_with_quotes_and_inches() {
    let text =
        "id|desc|fecha\r\n1|\"tubo | 5\"\" acero\"|2026-12-01\r\n2|tornillo 5\" x|2026-12-02\r\n";
    let mut raw = Encoding::Utf16Le.bom().to_vec();
    raw.extend(Encoding::Utf16Le.encode(text).unwrap());
    let l = detect(&raw).unwrap();
    assert_eq!(l.encoding.value, Encoding::Utf16Le);
    assert_eq!(l.delimiters().0, Some('|'));
    let plan = check(&l, &raw).unwrap();
    let f = file();
    let rows: Vec<Outcome> = convert(raw.as_slice(), &l, &plan, &f)
        .map(Result::unwrap)
        .collect();
    let Outcome::Loaded(r) = &rows[0] else {
        panic!("{:?}", rows[0])
    };
    assert_eq!(r.values[1], Value::Text("tubo | 5\" acero".into()));
    let Outcome::Loaded(r) = &rows[1] else {
        panic!("{:?}", rows[1])
    };
    assert_eq!(r.values[1], Value::Text("tornillo 5\" x".into()));
    assert_eq!(r.at.offset, Some(2 + 2 * 15 + 2 * 33));
}

#[test]
fn a_series_reads_its_dates_and_its_files() {
    let p = NamePattern::parse("ventas_{yyyy-mm-dd}.csv").unwrap();
    let d = |s: &str| chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap();
    assert_eq!(
        file_date(Some(&p), "ventas_2026-12-19.csv"),
        Some(d("2026-12-19"))
    );
    assert_eq!(file_date(Some(&p), "ventas_2026-02-30.csv"), None);
    assert_eq!(file_date(Some(&p), "otras_2026-12-19.csv"), None);
    let m = NamePattern::parse("cartera_{yyyy-mm}_*.txt").unwrap();
    assert_eq!(
        file_date(Some(&m), "cartera_2024-02_final.txt"),
        Some(d("2024-02-29"))
    );
    assert!(NamePattern::parse("x_{dd}.csv").is_none());
    assert!(NamePattern::parse("{yyyymmdd}_{yyyy-mm}").is_none());
    // A name's date is provenance: the cut of 2026-12-20 reads a file
    // named for the 21st, and a late file named for the 18th, by landed
    // order alone.
    let arrived = |name: &str, sha: &str, seq| Arrived {
        name: name.into(),
        sha256: sha.into(),
        seq,
    };
    let files = [
        arrived("ventas_2026-12-18.csv", "a", 1),
        arrived("ventas_2026-12-21.csv", "c", 2),
        arrived("copia.csv", "a", 3),
    ];
    let snap = files_for_cut(LoadStrategy::Snapshot, &files, &[], d("2026-12-20"), false).unwrap();
    assert_eq!(
        snap.files
            .iter()
            .map(|f| f.name.as_str())
            .collect::<Vec<_>>(),
        ["copia.csv"]
    );
    let inc = files_for_cut(
        LoadStrategy::Incremental,
        &files,
        &[],
        d("2026-12-20"),
        false,
    )
    .unwrap();
    // A file is its name: `copia.csv` holds `ventas_2026-12-18.csv`'s
    // content and is loaded under its own name all the same.
    assert_eq!(inc.files.len(), 3);
    let loaded: Vec<Loaded> = inc
        .files
        .iter()
        .map(|p| Loaded {
            name: p.name.clone(),
            sha256: p.sha256.clone(),
            cut: d("2026-12-20"),
            load: "l1".into(),
            seq: p.seq,
        })
        .collect();
    let late = [
        files.to_vec(),
        vec![arrived("ventas_2026-12-17.csv", "e", 4)],
    ]
    .concat();
    let next = files_for_cut(
        LoadStrategy::Incremental,
        &late,
        &loaded,
        d("2026-12-21"),
        false,
    )
    .unwrap();
    assert_eq!(next.files.len(), 1);
    assert_eq!(next.files[0].name, "ventas_2026-12-17.csv");
    assert_eq!(files_read(d("2026-12-20"), &loaded).len(), 3);
    assert_eq!(
        files_for_cut(LoadStrategy::Cdc, &files, &[], d("2026-12-20"), false)
            .unwrap_err()
            .code(),
        "cdc_not_supported"
    );
}

#[test]
fn a_layout_is_saved_and_read_back() {
    let mut l = detect(&clientes()).unwrap();
    l.columns[1]
        .ty
        .confirm("ana@entidad", "2026-12-20T10:00:00Z");
    let json = serde_json::to_string(&l).unwrap();
    assert!(
        json.contains(r#""origin":"confirmed","by":"ana@entidad""#),
        "{json}"
    );
    assert!(
        json.contains(r#""encoding":{"value":"windows-1252","origin":"detected""#),
        "{json}"
    );
    assert_eq!(
        serde_json::from_str::<quality_files::Layout>(&json).unwrap(),
        l
    );
}

/// The first file of a series may be its header alone: its names, not
/// `col_N`; a lone row of data stays a row.
#[test]
fn a_header_alone_is_a_header() {
    let l = detect(b"tipo_documento,numero_documento,nombres,fecha_nacimiento\n").unwrap();
    assert!(l.header.value);
    assert_eq!(
        l.names(),
        [
            "tipo_documento",
            "numero_documento",
            "nombres",
            "fecha_nacimiento"
        ]
    );
    let row = detect(b"CC,1020304050,Ana,1990-05-01\n").unwrap();
    assert!(!row.header.value);
    assert_eq!(row.names(), ["col_1", "col_2", "col_3", "col_4"]);
}

/// Fixed-width text has no separator: one column, and said so.
#[test]
fn fixed_width_text_is_told_apart() {
    let mut raw = String::new();
    for i in 1..=30 {
        raw.push_str(&format!(
            "{i:010}20261101{:012}DEBITO SUCURSAL    {:>15}0012{:<40}\n",
            i * 7,
            format!("{i}.50"),
            "Pago de servicios"
        ));
    }
    let l = detect(raw.as_bytes()).unwrap();
    assert_eq!(l.delimiters().0, None);
    assert_eq!(l.columns.len(), 1);
    assert!(quality_files::looks_fixed_width(raw.as_bytes()));
    // A list of codes, one per line, is one column but not fixed width.
    let codes = "codigo\n0012\n0345\n0999\n";
    assert!(!quality_files::looks_fixed_width(codes.as_bytes()));
}

/// Encodings and date forms are written by their standards' names (IANA
/// charsets, `DateTimeFormatter` patterns); the earlier names still read.
#[test]
fn standard_names_are_written_and_old_ones_read() {
    let to = |v: &serde_json::Value| serde_json::to_value(v).unwrap();
    for (old, new) in [
        ("utf8", "UTF-8"),
        ("utf8_bom", "UTF-8"),
        ("UTF-8-BOM", "UTF-8"),
        ("windows1252", "windows-1252"),
        ("latin1", "ISO-8859-1"),
    ] {
        let e: Encoding = serde_json::from_value(old.into()).unwrap();
        assert_eq!(serde_json::to_value(e).unwrap(), to(&new.into()));
        let back: Encoding = serde_json::from_value(new.into()).unwrap();
        assert_eq!(back, e);
    }
    for (old, new) in [
        ("dmy", "dd/MM/yyyy"),
        ("iso", "yyyy-MM-dd"),
        ("compact", "yyyyMMdd"),
        ("dmy_compact", "ddMMyyyy"),
    ] {
        let d: DateFormat = serde_json::from_value(old.into()).unwrap();
        assert_eq!(serde_json::to_value(d).unwrap(), to(&new.into()));
        assert_eq!(serde_json::from_value::<DateFormat>(new.into()).unwrap(), d);
    }
}

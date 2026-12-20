//! Classes by name and type, and by the sample when there is one.

use quality_columns::{
    classify, ColumnClass as C, ColumnFacts, Looks, Sample, Semantic, SilverType,
};

fn class(name: &str, declared: &str) -> C {
    classify(&ColumnFacts::named(name, declared)).class
}

#[test]
fn names_and_types_say_the_class() {
    for (name, declared, expected) in [
        ("Nit", "VARCHAR", C::Document),
        ("NumDocumento", "VARCHAR", C::Document),
        ("CedulaAsesor", "VARCHAR", C::Document),
        ("TipIdnent", "VARCHAR", C::DocumentType),
        ("TipoDocumento", "VARCHAR", C::DocumentType),
        ("Nombre", "VARCHAR", C::Name),
        ("PriApellido", "VARCHAR", C::Name),
        ("RazonSocial", "VARCHAR", C::Name),
        ("Email", "VARCHAR", C::Email),
        ("CorreoAsesor", "VARCHAR", C::Email),
        ("Correspondencia", "VARCHAR", C::Other),
        ("Celular", "VARCHAR", C::Mobile),
        ("RefTelefono1", "VARCHAR", C::Mobile),
        ("FecNacimiento", "DATE", C::BirthDate),
        ("FecUltActualiza", "DATE", C::Updated),
        ("FecCreacion", "TIMESTAMP(3)", C::Date),
        ("TotIngresos", "DECIMAL(18,2)", C::Amount),
        ("Valor", "DOUBLE", C::Amount),
        ("Valorizaciones", "DECIMAL(18,2)", C::Amount),
        ("NumHijos", "INTEGER", C::Other),
        ("Oficina", "VARCHAR", C::GroupingCode),
        ("OFICINA", "INTEGER", C::GroupingCode),
        ("Canal", "VARCHAR", C::GroupingCode),
        ("CodigoProducto", "INTEGER", C::GroupingCode),
        ("NomOficina", "VARCHAR", C::Other),
        ("NombreAgenciaAsesor", "VARCHAR", C::Name),
        ("CodAsesor", "VARCHAR", C::OwnerCode),
        ("Asesor", "VARCHAR", C::Other),
        ("Segmento", "VARCHAR", C::Segment),
        ("TipoPersona", "VARCHAR", C::Segment),
        ("IdActivo", "VARCHAR", C::Flag),
        ("Estado", "VARCHAR", C::Flag),
        ("Activo", "BOOLEAN", C::Flag),
        ("Direccion", "VARCHAR", C::Other),
    ] {
        assert_eq!(class(name, declared), expected, "{name} {declared}");
    }
}

#[test]
fn a_class_gives_its_types() {
    let c = classify(&ColumnFacts::named("TotIngresos", "DECIMAL(18,2)"));
    assert_eq!(
        (c.silver, c.semantic),
        (SilverType::Number, Some(Semantic::Amount))
    );
    assert!(c.expires);
    let c = classify(&ColumnFacts::named("OFICINA", "INTEGER"));
    assert_eq!(
        (c.silver, c.semantic),
        (SilverType::Text, Some(Semantic::Code))
    );
    let c = classify(&ColumnFacts::named("Activo", "BOOLEAN"));
    assert_eq!(
        (c.silver, c.semantic),
        (SilverType::Boolean, Some(Semantic::Flag))
    );
    let c = classify(&ColumnFacts::named("Nit", "VARCHAR"));
    assert!(!c.expires && !c.secondary);
}

#[test]
fn other_people_are_secondary() {
    for name in [
        "FamNit1",
        "NitSocio",
        "RefNombre1",
        "FamNombre2",
        "NombreEmp",
        "Nombre_Contraparte",
        "NombreTX",
    ] {
        assert!(
            classify(&ColumnFacts::named(name, "VARCHAR")).secondary,
            "{name}"
        );
    }
    for name in ["Nit", "Nombre", "PriApellido", "Empresa2"] {
        let secondary = classify(&ColumnFacts::named(name, "VARCHAR")).secondary;
        assert_eq!(secondary, name == "Empresa2", "{name}");
    }
}

fn sampled(name: &str, rows: u64, distinct: u64, looks: Looks, max_length: u32) -> C {
    let mut c = ColumnFacts::named(name, "VARCHAR");
    c.sample = Some(Sample {
        rows,
        empty: 0,
        distinct,
        min_length: Some(1),
        max_length: Some(max_length),
        looks,
    });
    classify(&c).class
}

#[test]
fn the_sample_says_what_the_name_does_not() {
    let all = |f: fn(&mut Looks)| {
        let mut l = Looks::default();
        f(&mut l);
        l
    };
    assert_eq!(
        sampled("c1", 100, 100, all(|l| l.email = 100), 30),
        C::Email
    );
    assert_eq!(
        sampled("c2", 100, 99, all(|l| l.mobile = 99), 10),
        C::Mobile
    );
    assert_eq!(
        sampled("c3", 100, 98, all(|l| l.document = 100), 10),
        C::Document
    );
    assert_eq!(sampled("c4", 100, 40, all(|l| l.date = 100), 10), C::Date);
    assert_eq!(sampled("c5", 100, 2, all(|l| l.flag = 100), 1), C::Flag);
    assert_eq!(sampled("c6", 100, 90, Looks::default(), 200), C::FreeText);
    // An owner word alone is a code when its sample is of numbers.
    assert_eq!(
        sampled("Asesor", 100, 30, all(|l| l.number = 100), 4),
        C::OwnerCode
    );
    assert_eq!(sampled("Asesor", 100, 30, Looks::default(), 40), C::Other);
    // A grouping word with as many values as rows is not a grouping code.
    assert_eq!(sampled("Oficina", 100, 100, Looks::default(), 5), C::Other);
    assert_eq!(sampled("Segmento", 100, 40, Looks::default(), 5), C::Other);
}

//! The defaults over Confiar's four mappings (names and types only, from
//! `catalog/datasets/*.yaml`; decision 0111, "Confiar against these
//! defaults"): the roles Confiar and the defaults agree on are proposed,
//! and none of the ones the calibration ruled wrong.

use quality_columns::{ColumnFacts, Role};
use quality_dimensions::defaults;
use quality_proposal::{propose, Options, TableProposal};

const FIELDS: &str = include_str!("fixtures/confiar-fields.tsv");

fn dataset(name: &str, key: &[&str]) -> TableProposal {
    let columns: Vec<ColumnFacts> = FIELDS
        .lines()
        .filter_map(|l| {
            let mut parts = l.split('\t');
            let (d, f, t) = (parts.next()?, parts.next()?, parts.next()?);
            let declared = match t {
                "number" => "DECIMAL(18,2)",
                "date" => "DATE",
                "boolean" => "BOOLEAN",
                _ => "VARCHAR",
            };
            (d == name).then(|| ColumnFacts::named(f, declared))
        })
        .collect();
    assert!(!columns.is_empty(), "{name}");
    let options = Options {
        key: Some(key.iter().map(ToString::to_string).collect()),
        ..Options::default()
    };
    propose(&columns, &defaults(), &options)
}

fn ids(p: &TableProposal) -> Vec<String> {
    p.columns
        .iter()
        .flat_map(|c| c.validations.iter().map(|v| v.id.clone()))
        .collect()
}

fn none_of(p: &TableProposal, role: Role, fields: &[&str]) {
    let with = p.with_role(role);
    for f in fields {
        assert!(!with.contains(f), "{f} has {}: {with:?}", role.name());
    }
}

const IDENTITY: [Role; 4] = [
    Role::DocumentNumber,
    Role::DocumentType,
    Role::DisplayName,
    Role::Entity,
];

#[test]
fn natural_persons() {
    let p = dataset("clientes_naturales", &["Nit"]);
    assert_eq!(p.with_role(Role::DocumentType), ["TipIdnent"]);
    assert_eq!(p.with_role(Role::DocumentNumber), ["Nit"]);
    assert_eq!(
        p.with_role(Role::DisplayName),
        ["Nombre", "PriApellido", "SdoApellido"]
    );
    assert_eq!(p.with_role(Role::OutlierAmount), ["TotIngresos"]);
    let drift = p.with_role(Role::Drift);
    for f in ["TotIngresos", "TotActivos", "TotPasivos", "Salario"] {
        assert!(drift.contains(&f), "{f}: {drift:?}");
    }
    assert!(p.with_role(Role::Dimension).contains(&"Oficina"));
    assert!(p.with_role(Role::Dimension).contains(&"CodAsesor"));
    none_of(&p, Role::Dimension, &["NomOficina", "Asesor"]);
    for role in IDENTITY {
        none_of(
            &p,
            role,
            &[
                "FamNit1",
                "FamNit2",
                "RefNombre1",
                "RefNombre2",
                "FamNombre1",
                "FamNombre2",
                "NombreEmp",
            ],
        );
    }
    none_of(&p, Role::Drift, &["OtrIngresos", "Ahorros"]);
    let ids = ids(&p);
    for id in [
        "MAP-Nit-required",
        "MAP-Nit-format",
        "MAP-Nit-unique",
        "MAP-FecNacimiento-range",
    ] {
        assert!(ids.contains(&id.to_string()), "{id}");
    }
    assert_eq!(ids.iter().filter(|i| i.ends_with("-unique")).count(), 1);
    assert_eq!(p.key, ["Nit"]);
    let t = p.timeliness.as_ref().unwrap();
    assert_eq!(t.date, "FecUltActualiza");
    assert!(t.fields.contains(&"Email".to_string()));
    assert_eq!(p.accuracy.len(), 1);
    assert_eq!(
        (
            p.accuracy[0].income.as_str(),
            p.accuracy[0].expenses.as_str()
        ),
        ("TotIngresos", "TotEgresos")
    );
}

#[test]
fn companies() {
    let p = dataset("clientes_juridicas", &["Nit"]);
    assert_eq!(p.with_role(Role::DocumentType), ["TipIdnent"]);
    assert_eq!(p.with_role(Role::DocumentNumber), ["Nit"]);
    assert_eq!(p.with_role(Role::DisplayName), ["Nombre"]);
    assert_eq!(p.with_role(Role::OutlierAmount), ["TotIngresosNoFin"]);
    assert!(p.with_role(Role::Drift).contains(&"TotIngresosNoFin"));
    none_of(
        &p,
        Role::Drift,
        &[
            "Ingresos",
            "IngresosFinanc",
            "OtrosIngresos",
            "Valorizaciones",
        ],
    );
    assert!(p.with_role(Role::Dimension).contains(&"OFICINA"));
    none_of(&p, Role::Dimension, &["NomOficina", "Asesor"]);
    for role in IDENTITY {
        none_of(&p, role, &["NitSocio", "NomSocio", "ApeSocio"]);
    }
}

#[test]
fn transactions() {
    let p = dataset("detallado_operaciones", &["IdDetalladoOperaciones"]);
    assert_eq!(p.with_role(Role::Drift), ["Valor"]);
    assert_eq!(p.with_role(Role::OutlierAmount), ["Valor"]);
    let dims = p.with_role(Role::Dimension);
    assert!(
        dims.contains(&"Oficina") && dims.contains(&"Canal"),
        "{dims:?}"
    );
    for role in IDENTITY {
        none_of(
            &p,
            role,
            &["NombreTX", "Nombre_Contraparte", "Numero_Contraparte"],
        );
    }
    // Nit and Documento repeat by design: uniqueness only on the key.
    let ids = ids(&p);
    assert!(!ids.contains(&"MAP-Nit-unique".to_string()));
    assert!(!ids.contains(&"MAP-Documento-unique".to_string()));
    assert!(ids.contains(&"MAP-IdDetalladoOperaciones-unique".to_string()));
    let c = p.field("Valor").unwrap();
    assert!(c.validations.iter().any(|v| v.id == "MAP-Valor-range"));
}

#[test]
fn advisors() {
    let p = dataset("asesores", &["CodigoEscalaAsesor"]);
    assert!(p.with_role(Role::DisplayName).contains(&"NombreAsesor"));
    assert_eq!(p.with_role(Role::DocumentNumber), ["CedulaAsesor"]);
    none_of(&p, Role::Dimension, &["NombreAgenciaAsesor"]);
}

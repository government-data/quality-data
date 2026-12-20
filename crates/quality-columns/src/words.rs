//! The words that say what a column is, in one place (decision 0111,
//! point 2 and its calibration against Confiar). Spanish and English,
//! folded (lowercase, no accents). `contains` lists match anywhere in the
//! folded name; `part` lists match one whole part of it (short words that
//! would hide inside others: `nit` in `unitario`, `tot` in `factotum`).

/// A document number (contains).
pub const DOCUMENT: &[&str] = &[
    "cedula",
    "documento",
    "numdoc",
    "numid",
    "identificacion",
    "document",
    "passport",
    "pasaporte",
];
/// A document number (part).
pub const DOCUMENT_PART: &[&str] = &["nit", "cc", "dni", "rut", "ruc"];
/// The kind of a document (contains).
pub const DOCUMENT_TYPE: &[&str] = &[
    "tipodoc",
    "tipoid",
    "tipidnent",
    "tipoidentificacion",
    "documenttype",
    "doctype",
    "idtype",
];
/// A person's or company's name (contains).
pub const NAME: &[&str] = &[
    "nombre",
    "apellido",
    "razonsocial",
    "firstname",
    "lastname",
    "surname",
];
/// A surname, which goes after the given names in a display name (contains).
pub const SURNAME: &[&str] = &["apellido", "lastname", "surname"];
/// An e-mail (contains).
pub const EMAIL: &[&str] = &["correo", "email", "mail"];
/// A mobile or phone (contains).
pub const MOBILE: &[&str] = &["celular", "movil", "telefono", "mobile", "phone"];
/// A date by its first part, when the engine does not declare one.
pub const DATE_PART: &[&str] = &["fec", "fecha", "date"];
/// A birth date (contains).
pub const BIRTH: &[&str] = &["nacimiento", "fecnac", "birth"];
/// An update date (contains).
pub const UPDATED: &[&str] = &["actualiza", "update", "modifica", "modified"];
/// A money amount (contains).
pub const AMOUNT: &[&str] = &[
    "ingreso",
    "egreso",
    "gasto",
    "activo",
    "pasivo",
    "patrimonio",
    "patriminio",
    "salario",
    "valor",
    "monto",
    "saldo",
    "income",
    "expense",
    "asset",
    "liabilit",
    "salary",
    "amount",
    "balance",
    "value",
    "debit",
    "credit",
    "importe",
];
/// An income (contains), for accuracy's pair and the outlier amount.
pub const INCOME: &[&str] = &["ingreso", "income"];
/// An expense (contains), for accuracy's pair.
pub const EXPENSE: &[&str] = &["egreso", "gasto", "expense"];
/// The amounts whose distribution drifts (contains): income, assets,
/// liabilities, salary, value.
pub const DRIFT: &[&str] = &[
    "ingreso", "income", "activo", "asset", "pasivo", "liabilit", "salario", "salary", "valor",
    "value",
];
/// A total (part), preferred for drift and the outlier amount.
pub const TOTAL_PART: &[&str] = &["tot", "total"];
/// A total (contains), for names written in one part (`Activostotales`).
pub const TOTAL: &[&str] = &["total"];
/// A grouping code (contains).
pub const GROUPING: &[&str] = &[
    "oficina", "agencia", "sucursal", "canal", "zona", "region", "producto", "office", "branch",
    "channel", "product",
];
/// The owner of a record (contains; decision 0112).
pub const OWNER: &[&str] = &["asesor", "responsable", "ejecutivo", "advisor", "owner"];
/// Says a column holds a code (part).
pub const CODE_PART: &[&str] = &["cod", "codigo", "code", "id", "cd", "num", "nro"];
/// Says a column holds a name, not a code (part).
pub const NAME_PART: &[&str] = &["nom", "nombre", "name", "desc", "descripcion"];
/// A segment (contains).
pub const SEGMENT: &[&str] = &[
    "segmento",
    "segment",
    "tipocliente",
    "clienttype",
    "tipopersona",
];
/// A state or yes/no (contains).
pub const FLAG: &[&str] = &["estado", "activo", "active", "status", "vigente"];
/// Someone other than the record's holder (part or contains): a
/// reference, a relative, a partner, an employer, a counterparty, a
/// transaction's party. Their names and documents get no identity role.
pub const SECONDARY_PART: &[&str] = &["ref", "fam", "emp", "tx", "conyuge"];
pub const SECONDARY: &[&str] = &["socio", "contraparte", "referencia", "familiar", "empresa"];
/// Values that lose validity over time: contact, address, income, work.
pub const EXPIRES: &[&str] = &[
    "correo",
    "email",
    "telefono",
    "celular",
    "phone",
    "mobile",
    "direccion",
    "address",
    "ingreso",
    "income",
    "salario",
    "salary",
    "ocupacion",
    "occupation",
    "actividad",
    "empresa",
    "employer",
    "cargo",
];
/// A value or amount by itself (contains), for the outlier amount when the
/// table has no income.
pub const VALUE: &[&str] = &["valor", "value", "monto", "amount"];

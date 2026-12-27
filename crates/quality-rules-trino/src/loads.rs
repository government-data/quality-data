//! Bronze and silver loaded append-only (decision 0090, point 5): every
//! extraction is a new `_load` (its job id) in the `(cut, _load)`
//! partition, never a delete and insert; readers take the cut's accepted
//! load, pinned to its snapshot. Silver keeps the bronze load it was
//! derived from and the derivation's digest (`_mapping`, point 8.5).
//! Existing tables evolve to `(cut, _load)` and are optimized once, so a
//! superseded load's delete drops whole files (T3).

use quality::layers::{SourceClass, DERIVED_BY, ENTITY_KEY, KEY_NORMALIZED};
use quality::mapping::{same_name, FieldRole, Kind, LoadStrategy, Mapping, NOT_DERIVED};
use quality_rules_sql::{quote_text, Cut};

use crate::extract::bronze_type;
use crate::icd::{key, with_role};
use crate::read::{pinned, typed_select_with, Pinned, TablePath};
use crate::{quoted, Error, Statement};

/// The load column every bronze and silver row carries.
pub const LOAD: &str = "_load";

/// The cut's accepted load: its id, or `None` for rows written before
/// loads existed (`_load` `NULL`, read as the cut's load until replaced).
/// An incremental dataset's cut reads its window `across` the loads that
/// hold it instead (decision 0109).
#[derive(Debug, Clone, Copy)]
pub struct Accepted<'a> {
    pub cut: &'a Cut,
    pub load: Option<&'a str>,
    pub across: Option<Across<'a>>,
}

/// A cut's window read across loads (decision 0109): each piece's days
/// from its load, by the table's `column` (the source's in bronze, the
/// field in silver).
///
/// A keyed load (`upsert`, `cdc`) names its `key`'s columns: each key's
/// row is read from the newest of the pieces' loads that holds it, none
/// when that row is a deletion (`deletions`, [`DELETED`]); the result is
/// then kept to the pieces' days by `column`, unless it is empty (no
/// window).
///
/// A files dataset's cut (decision 0114, amended 2026-12-21) is read by
/// file instead (`files`): each loaded file's rows (`_file`) from the load
/// that holds its content read; no day kept, `pieces` unused. With a
/// `key`, each key's rows come from the file with the highest `order`
/// (landed last).
#[derive(Debug, Clone, Copy)]
pub struct Across<'a> {
    pub column: &'a str,
    pub pieces: &'a [Piece],
    pub key: &'a [String],
    pub deletions: bool,
    pub files: Option<&'a [FilePiece]>,
}

/// A loaded file's rows a files cut reads: of the load `load` of `cut`,
/// the rows whose `_file` is `file`; `order`, its landed order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilePiece {
    pub cut: Cut,
    pub load: String,
    pub file: String,
    pub order: u64,
}

/// The column a file's row names its file by (`<sha256>/<name>`).
const FILE: &str = "_file";

/// The column a `cdc` load marks a key the source deleted with.
pub const DELETED: &str = "_deleted";

/// Days of a window, from `first` (included) to `until` (left out), read
/// from the accepted load of `cut`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Piece {
    pub cut: Cut,
    pub load: Option<String>,
    pub first: Cut,
    pub until: Cut,
}

impl<'a> Accepted<'a> {
    /// The cut's one accepted load.
    pub fn load(cut: &'a Cut, load: Option<&'a str>) -> Self {
        Self {
            cut,
            load,
            across: None,
        }
    }
}

fn load_is(load: Option<&str>) -> Result<String, Error> {
    Ok(match load {
        Some(l) => format!("{LOAD} = {}", quote_text(l)?),
        None => format!("{LOAD} IS NULL"),
    })
}

fn plain(sql: String) -> Statement {
    Statement { sql }
}

fn table(t: &TablePath) -> Result<String, Error> {
    Ok(format!(
        "{}.{}.{}",
        quoted(&t.catalog)?,
        quoted(&t.namespace)?,
        quoted(&t.table)?
    ))
}

/// The accepted load of a cut at its recorded snapshot, as a relation.
pub fn accepted(p: &Pinned, a: &Accepted<'_>) -> Result<String, Error> {
    accepted_in(&pinned(p)?, a)
}

/// The accepted load of a cut in `from`, a pinned table (`pinned_by`).
pub fn accepted_in(from: &str, a: &Accepted<'_>) -> Result<String, Error> {
    let Some(across) = a.across else {
        return Ok(format!(
            "(SELECT * FROM {from} WHERE cut = {} AND {})",
            a.cut.literal(),
            load_is(a.load)?
        ));
    };
    if let Some(files) = across.files {
        return files_in(from, files, across.key);
    }
    if across.pieces.is_empty() {
        return Ok(format!("(SELECT * FROM {from} WHERE FALSE)"));
    }
    if !across.key.is_empty() {
        return keyed_in(from, &across);
    }
    let c = quoted(across.column)?;
    let pieces = across
        .pieces
        .iter()
        .map(|p| {
            Ok(format!(
                "(cut = {} AND {} AND {c} >= {} AND {c} < {})",
                p.cut.literal(),
                load_is(p.load.as_deref())?,
                p.first.literal(),
                p.until.literal()
            ))
        })
        .collect::<Result<Vec<_>, Error>>()?;
    Ok(format!(
        "(SELECT * FROM {from} WHERE {})",
        pieces.join(" OR ")
    ))
}

/// The loaded files' rows, `alias.` before each column: by load, the
/// files read from it.
fn files_where(alias: &str, files: &[FilePiece]) -> Result<String, Error> {
    let mut by_load: Vec<(&FilePiece, Vec<String>)> = Vec::new();
    for f in files {
        let lit = quote_text(&f.file)?;
        match by_load
            .iter_mut()
            .find(|(p, _)| p.cut == f.cut && p.load == f.load)
        {
            Some((_, v)) => v.push(lit),
            None => by_load.push((f, vec![lit])),
        }
    }
    let each = by_load
        .iter()
        .map(|(p, lits)| {
            Ok(format!(
                "({alias}cut = {} AND {alias}{LOAD} = {} AND {alias}{FILE} IN ({}))",
                p.cut.literal(),
                quote_text(&p.load)?,
                lits.join(", ")
            ))
        })
        .collect::<Result<Vec<_>, Error>>()?;
    Ok(format!("({})", each.join(" OR ")))
}

/// [`accepted_in`] of a files cut: the loaded files' rows; with a key,
/// each key's from the file landed last that holds it (no row of another
/// file of a lower order holds it then).
fn files_in(from: &str, files: &[FilePiece], key: &[String]) -> Result<String, Error> {
    if files.is_empty() {
        return Ok(format!("(SELECT * FROM {from} WHERE FALSE)"));
    }
    if key.is_empty() {
        return Ok(format!(
            "(SELECT * FROM {from} WHERE {})",
            files_where("", files)?
        ));
    }
    let order = |alias: &str| -> Result<String, Error> {
        let arms = files
            .iter()
            .map(|f| Ok(format!("WHEN {} THEN {}", quote_text(&f.file)?, f.order)))
            .collect::<Result<Vec<_>, Error>>()?;
        Ok(format!("(CASE {alias}.{FILE} {} END)", arms.join(" ")))
    };
    let same_key = key
        .iter()
        .map(|k| {
            let k = quoted(k)?;
            Ok(format!("n.{k} = o.{k}"))
        })
        .collect::<Result<Vec<_>, Error>>()?;
    Ok(format!(
        "(SELECT o.* FROM {from} o WHERE {} AND NOT EXISTS (SELECT 1 FROM {from} n \
         WHERE {} AND {} AND {} > {}))",
        files_where("o.", files)?,
        files_where("n.", files)?,
        same_key.join(" AND "),
        order("n")?,
        order("o")?
    ))
}

/// [`accepted_in`] of a keyed load: the rows of the pieces' loads no newer
/// load holds the key of, its deletions left out, then the window's days.
fn keyed_in(from: &str, across: &Across<'_>) -> Result<String, Error> {
    let loads = |alias: &str| -> Result<String, Error> {
        let each = across
            .pieces
            .iter()
            .map(|p| {
                Ok(format!(
                    "({alias}.cut = {} AND {alias}.{})",
                    p.cut.literal(),
                    load_is(p.load.as_deref())?
                ))
            })
            .collect::<Result<Vec<_>, Error>>()?;
        Ok(format!("({})", each.join(" OR ")))
    };
    let same_key = across
        .key
        .iter()
        .map(|k| {
            let k = quoted(k)?;
            Ok(format!("n.{k} = o.{k}"))
        })
        .collect::<Result<Vec<_>, Error>>()?;
    let mut keep = vec![
        loads("o")?,
        format!(
            "NOT EXISTS (SELECT 1 FROM {from} n WHERE {} AND n.cut > o.cut AND {})",
            loads("n")?,
            same_key.join(" AND ")
        ),
    ];
    if across.deletions {
        keep.push(format!("o.{DELETED} IS NOT TRUE"));
    }
    if !across.column.is_empty() {
        let c = quoted(across.column)?;
        let first = across
            .pieces
            .iter()
            .map(|p| &p.first)
            .min_by_key(|c| c.literal());
        let until = across
            .pieces
            .iter()
            .map(|p| &p.until)
            .max_by_key(|c| c.literal());
        if let (Some(first), Some(until)) = (first, until) {
            keep.push(format!(
                "o.{c} >= {} AND o.{c} < {}",
                first.literal(),
                until.literal()
            ));
        }
    }
    Ok(format!(
        "(SELECT o.* FROM {from} o WHERE {})",
        keep.join(" AND ")
    ))
}

/// A field's silver type.
fn silver_type(kind: Kind) -> &'static str {
    match kind {
        Kind::Text => "VARCHAR",
        Kind::Number => "DOUBLE",
        Kind::Date => "DATE",
        Kind::Boolean => "BOOLEAN",
    }
}

/// Silver's columns but `cut` and `_load`, in the derivation's order; a
/// files dataset's rows keep their provenance (decision 0114, point 5),
/// by which a cut reads each file's rows from its load.
fn silver_columns(mapping: &Mapping, provenance: bool) -> Vec<(String, &'static str)> {
    let mut cols: Vec<(String, &'static str)> = mapping
        .fields
        .iter()
        .map(|(n, f)| (n.clone(), silver_type(f.value.kind)))
        .collect();
    cols.extend(
        mapping
            .derived
            .iter()
            .map(|(n, d)| (n.clone(), silver_type(d.value.kind))),
    );
    if !mapping.derived.is_empty() {
        cols.push((NOT_DERIVED.into(), "VARCHAR"));
    }
    if !with_role(mapping, FieldRole::Entity).is_empty() {
        cols.push((ENTITY_KEY.into(), "VARCHAR"));
        cols.push((KEY_NORMALIZED.into(), "BOOLEAN"));
    }
    cols.push((DERIVED_BY.into(), "VARCHAR"));
    if mapping.strategy() == LoadStrategy::Cdc {
        cols.push((DELETED.into(), "BOOLEAN"));
    }
    if provenance {
        cols.extend(
            crate::files::PROVENANCE_COLUMNS
                .iter()
                .map(|(n, t)| ((*n).into(), *t)),
        );
    }
    cols
}

/// A new silver table, partitioned by `(cut, _load)` from the start.
pub fn create_silver(t: &TablePath, mapping: &Mapping) -> Result<Statement, Error> {
    let mut defs = Vec::new();
    for (n, ty) in silver_columns(mapping, false) {
        defs.push(format!("{} {ty}", quoted(&n)?));
    }
    defs.push(format!("cut DATE, {LOAD} VARCHAR"));
    Ok(plain(format!(
        "CREATE TABLE IF NOT EXISTS {} ({}) WITH (partitioning = ARRAY['cut', '{LOAD}'])",
        table(t)?,
        defs.join(", ")
    )))
}

/// A dataset's layer schema, created if missing (decision 0090, ruling of
/// 2026-12-01 on finding (1)): a `prepare` makes its own `<d>_bronze` and
/// `<d>_silver` before their tables. It can run twice.
pub fn create_schema(catalog: &str, namespace: &str) -> Result<Statement, Error> {
    Ok(plain(format!(
        "CREATE SCHEMA IF NOT EXISTS {}.{}",
        quoted(catalog)?,
        quoted(namespace)?
    )))
}

/// A `prepare` job's statements (decision 0090, rulings 66 and 68): the
/// dataset's bronze table (each mapped column, typed by `bronze_type` of
/// the type Trino lists it with in `source_columns`) and its silver table
/// (none for a dataset read from bronze, decision 0061 point 2), each
/// created if missing, then every column added if missing, so a mapping
/// whose columns changed is prepared again. Each can run twice.
pub fn prepare(
    bronze: &TablePath,
    silver: Option<&TablePath>,
    mapping: &Mapping,
    source_columns: &[(String, String)],
) -> Result<Vec<Statement>, Error> {
    let mut bronze_cols: Vec<(String, String)> = Vec::new();
    for f in mapping.fields.values() {
        let c = &f.value.column;
        if bronze_cols.iter().any(|(n, _)| same_name(c, n)) {
            continue;
        }
        // Bronze takes the listed name: Trino's, in lower case.
        let (listed, ty) = source_columns
            .iter()
            .find(|(n, _)| same_name(c, n))
            .ok_or_else(|| Error::UnknownField(c.clone()))?;
        bronze_cols.push((listed.clone(), bronze_type(ty).0));
    }
    // A `cdc` load marks the keys the source deleted (decision 0109).
    if mapping.strategy() == LoadStrategy::Cdc {
        bronze_cols.push((DELETED.into(), "BOOLEAN".into()));
    }
    // A file's rows keep where they came from (decision 0114, point 5).
    let mut provenance = false;
    for (p, ty) in crate::files::PROVENANCE_COLUMNS {
        if source_columns.iter().any(|(n, _)| n == p) {
            bronze_cols.push((p.into(), ty.into()));
            provenance = true;
        }
    }
    let silver_cols: Vec<(String, String)> = silver_columns(mapping, provenance)
        .into_iter()
        .map(|(n, t)| (n, t.to_string()))
        .collect();
    let mut out = Vec::new();
    let layers = std::iter::once((bronze, bronze_cols)).chain(silver.map(|s| (s, silver_cols)));
    for (t, cols) in layers {
        let mut defs = Vec::new();
        for (n, ty) in &cols {
            defs.push(format!("{} {ty}", quoted(n)?));
        }
        defs.push(format!("cut DATE, {LOAD} VARCHAR"));
        let at = table(t)?;
        out.push(plain(format!(
            "CREATE TABLE IF NOT EXISTS {at} ({}) WITH (partitioning = ARRAY['cut', '{LOAD}'])",
            defs.join(", ")
        )));
        for (n, ty) in &cols {
            out.push(plain(format!(
                "ALTER TABLE {at} ADD COLUMN IF NOT EXISTS {} {ty}",
                quoted(n)?
            )));
        }
    }
    Ok(out)
}

/// The silver derivation of one bronze load: every field typed as mapped,
/// the entity's key normalized and whether it did, the derivation's
/// `digest`, the cut and the bronze load it came from. One `INSERT`.
pub fn derive_silver(
    silver: &TablePath,
    mapping: &Mapping,
    bronze: (&Pinned, &Accepted<'_>),
    load: &str,
    digest: &str,
    source: impl Fn(&str) -> SourceClass,
) -> Result<Statement, Error> {
    let from = accepted(bronze.0, bronze.1)?;
    derive_silver_from(silver, mapping, (&from, bronze.1.cut), load, digest, source)
}

/// [`derive_silver`] from `from`, the cut's accepted bronze load as a
/// relation (one pinned by a placeholder, [`accepted_in`]).
pub fn derive_silver_from(
    silver: &TablePath,
    mapping: &Mapping,
    (from, cut): (&str, &Cut),
    load: &str,
    digest: &str,
    source: impl Fn(&str) -> SourceClass,
) -> Result<Statement, Error> {
    derive_silver_with(silver, mapping, (from, cut), (load, digest), source, false)
}

/// [`derive_silver_from`], a files dataset's rows (`provenance`) keeping
/// their `_file`, `_sheet`, `_line` and `_offset` (decision 0114, point 5).
pub fn derive_silver_with(
    silver: &TablePath,
    mapping: &Mapping,
    (from, cut): (&str, &Cut),
    (load, digest): (&str, &str),
    source: impl Fn(&str) -> SourceClass,
    provenance: bool,
) -> Result<Statement, Error> {
    let cdc = mapping.strategy() == LoadStrategy::Cdc;
    let mut carried = Vec::new();
    if cdc {
        carried.push(format!("{} AS {}", quoted(DELETED)?, quoted(DELETED)?));
    }
    if provenance {
        for (p, _) in crate::files::PROVENANCE_COLUMNS {
            carried.push(format!("{} AS {}", quoted(p)?, quoted(p)?));
        }
    }
    let typed = typed_select_with(mapping, &format!("{from} b"), source, &carried)?;
    let entity = with_role(mapping, FieldRole::Entity);
    let mut extra = Vec::new();
    if !entity.is_empty() {
        let k = key(mapping, &entity)?;
        let present: Vec<String> = entity
            .iter()
            .map(|f| {
                Ok(format!(
                    "NULLIF(trim(BOTH concat(' ', chr(160)) FROM CAST({} AS VARCHAR)), '') IS NOT NULL",
                    quoted(f)?
                ))
            })
            .collect::<Result<_, Error>>()?;
        extra.push(k.clone());
        extra.push(format!(
            "CASE WHEN ({k}) IS NOT NULL THEN TRUE WHEN {} THEN FALSE END",
            present.join(" OR ")
        ));
    }
    extra.push(quote_text(digest)?);
    if cdc {
        extra.push(quoted(DELETED)?);
    }
    if provenance {
        for (p, _) in crate::files::PROVENANCE_COLUMNS {
            extra.push(quoted(p)?);
        }
    }
    extra.push(cut.literal());
    extra.push(quote_text(load)?);
    let mut names = Vec::new();
    for (n, _) in silver_columns(mapping, provenance) {
        names.push(quoted(&n)?);
    }
    names.push(format!("cut, {LOAD}"));
    let mut fields: Vec<String> = mapping
        .fields
        .keys()
        .map(|f| quoted(f))
        .collect::<Result<_, _>>()?;
    fields.extend(derived_values(mapping)?);
    Ok(plain(format!(
        "INSERT INTO {} ({}) SELECT {}, {} FROM ({typed}) s",
        table(silver)?,
        names.join(", "),
        fields.join(", "),
        extra.join(", ")
    )))
}

/// Each derived field's value over the typed row `s` (its expression,
/// tried and cast to its type), then `_not_derived`: the derived fields
/// whose inputs were all present but gave no value, by name, or null.
fn derived_values(mapping: &Mapping) -> Result<Vec<String>, Error> {
    if mapping.derived.is_empty() {
        return Ok(Vec::new());
    }
    let mut values = Vec::new();
    let mut failed = Vec::new();
    for (name, d) in &mapping.derived {
        let p = mapping
            .derived_sql(name)
            .map_err(|_| Error::UnknownField(name.clone()))?;
        let value = format!(
            "TRY(CAST({} AS {}))",
            p.sql,
            silver_type(d.value.kind)
        );
        let present: Vec<String> = p
            .fields
            .iter()
            .map(|f| Ok(format!("s.{} IS NOT NULL", quoted(f)?)))
            .collect::<Result<_, Error>>()?;
        let inputs = if present.is_empty() {
            "TRUE".to_string()
        } else {
            present.join(" AND ")
        };
        failed.push(format!(
            "CASE WHEN {inputs} AND {value} IS NULL THEN {} END",
            quote_text(name)?
        ));
        values.push(value);
    }
    values.push(format!("NULLIF(concat_ws(',', {}), '')", failed.join(", ")));
    Ok(values)
}

/// A load's rows of a cut whose derived fields could not all be derived,
/// as one column `n` (decision 0114, amendment of 2026-12-27, ruling 7).
pub fn not_derived_count(t: &TablePath, cut: &Cut, load: &str) -> Result<Statement, Error> {
    Ok(plain(format!(
        "SELECT count(*) AS n FROM {} WHERE cut = {} AND {LOAD} = {} AND {} IS NOT NULL",
        table(t)?,
        cut.literal(),
        quote_text(load)?,
        quoted(NOT_DERIVED)?
    )))
}

/// An existing bronze or silver table moved to loads, in order: the
/// column, the partitioning, and one `optimize` that rewrites the old
/// spec's files (T3: until then a load's delete writes delete files).
/// Each can run twice.
pub fn migrate_to_loads(t: &TablePath) -> Result<Vec<Statement>, Error> {
    let t = table(t)?;
    Ok(vec![
        plain(format!(
            "ALTER TABLE {t} ADD COLUMN IF NOT EXISTS {LOAD} VARCHAR"
        )),
        plain(format!(
            "ALTER TABLE {t} SET PROPERTIES partitioning = ARRAY['cut', '{LOAD}']"
        )),
        plain(format!("ALTER TABLE {t} EXECUTE optimize")),
    ])
}

/// The loads a cut has, from `"t$partitions"`: a superseded one is deleted
/// only when listed here (RustFS refuses an empty delete).
pub fn loads_of_cut(t: &TablePath, cut: &Cut) -> Result<Statement, Error> {
    let parts = TablePath {
        table: format!("{}$partitions", t.table),
        ..t.clone()
    };
    Ok(plain(format!(
        "SELECT partition.{LOAD} FROM {} WHERE partition.cut = {}",
        table(&parts)?,
        cut.literal()
    )))
}

/// A load's rows of a cut, counted: an extract's retry deletes its own
/// earlier attempt's rows only after this showed some (decision 0090,
/// ruling 67).
pub fn load_rows(t: &TablePath, cut: &Cut, load: &str) -> Result<Statement, Error> {
    Ok(plain(format!(
        "SELECT count(*) FROM {} WHERE cut = {} AND {LOAD} = {}",
        table(t)?,
        cut.literal(),
        quote_text(load)?
    )))
}

/// A load's rows in `t`, as one column `n`: what the load brought, read
/// back for its watch (decision 0115).
pub fn load_count(t: &TablePath, cut: &Cut, load: &str) -> Result<Statement, Error> {
    Ok(plain(format!(
        "SELECT count(*) AS n FROM {} WHERE cut = {} AND {LOAD} = {}",
        table(t)?,
        cut.literal(),
        quote_text(load)?
    )))
}

/// A table's columns and their types as Trino declares them, in order:
/// what an extract reports of bronze (ruling 64).
pub fn table_columns(t: &TablePath) -> Result<Statement, Error> {
    Ok(plain(format!(
        "SELECT column_name, data_type FROM {}.\"information_schema\".\"columns\" \
         WHERE table_schema = {} AND table_name = {} ORDER BY ordinal_position",
        quoted(&t.catalog)?,
        quote_text(&t.namespace)?,
        quote_text(&t.table)?
    )))
}

/// A superseded load's rows, by partition only: whole files go.
pub fn delete_load(t: &TablePath, cut: &Cut, load: &str) -> Result<Statement, Error> {
    Ok(plain(format!(
        "DELETE FROM {} WHERE cut = {} AND {LOAD} = {}",
        table(t)?,
        cut.literal(),
        quote_text(load)?
    )))
}

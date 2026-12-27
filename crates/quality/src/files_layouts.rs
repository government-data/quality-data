//! A part's layout (decision 0114, point 7): guessed from a landed file,
//! confirmed and saved by a person, then the part's listing. Pure helpers
//! (the Trino column names, the listing, a series suggested from a file's
//! name) and the store of `quality.source_file_layouts`.
//!
//! A layout keeps the file's own column names (a later file's header is
//! checked against them); its Parquet and Trino columns are those names
//! made plain ([`column_names`]): lower case, `[a-z0-9_]`, unique, never
//! starting with `_` (the platform's provenance columns do).

use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use quality_files::{Layout, NamePattern, PROVENANCE};
use serde::Serialize;
use sqlx::{PgPool, Postgres, Transaction};
use utoipa::ToSchema;

/// The longest column name a layout takes.
const MAX_COLUMN: usize = 128;
/// The most columns a layout takes.
pub const MAX_COLUMNS: usize = 1000;

/// The Trino (and Parquet) names of a layout's columns, in order.
#[must_use]
pub fn column_names<S: AsRef<str>>(names: &[S]) -> Vec<String> {
    let mut seen = BTreeSet::new();
    names
        .iter()
        .enumerate()
        .map(|(i, raw)| {
            let raw = raw.as_ref();
            let mut plain = String::new();
            for c in raw.trim().to_lowercase().chars() {
                let c = match c {
                    'á' | 'à' | 'ä' | 'â' => 'a',
                    'é' | 'è' | 'ë' | 'ê' => 'e',
                    'í' | 'ì' | 'ï' | 'î' => 'i',
                    'ó' | 'ò' | 'ö' | 'ô' => 'o',
                    'ú' | 'ù' | 'ü' | 'û' => 'u',
                    'ñ' => 'n',
                    c if c.is_ascii_alphanumeric() => c,
                    _ => '_',
                };
                if !(c == '_' && plain.ends_with('_')) {
                    plain.push(c);
                }
            }
            let mut base = plain.trim_matches('_').to_string();
            if base.is_empty() {
                base = format!("col_{}", i + 1);
            } else if base.starts_with(|c: char| c.is_ascii_digit()) {
                base = format!("c_{base}");
            }
            base.truncate(60);
            let mut name = base.clone();
            let mut k = 2;
            while !seen.insert(name.clone()) {
                name = format!("{base}_{k}");
                k += 1;
            }
            name
        })
        .collect()
}

/// The provenance columns' Trino types, in [`PROVENANCE`]'s order.
pub const PROVENANCE_TYPES: [&str; 4] = ["varchar", "varchar", "bigint", "bigint"];

/// A part's listing: its table's columns (Trino name, Trino type) then
/// the provenance columns.
#[must_use]
pub fn listing(layout: &Layout) -> Vec<(String, String)> {
    let names = column_names(&layout.names());
    let mut out: Vec<(String, String)> = names
        .into_iter()
        .zip(layout.table_columns().iter())
        .map(|(n, c)| (n, c.ty.value.trino_type()))
        .collect();
    out.extend(
        PROVENANCE
            .iter()
            .zip(PROVENANCE_TYPES)
            .map(|(n, t)| ((*n).to_string(), t.to_string())),
    );
    out
}

/// Why a layout is not saved.
#[must_use]
pub fn invalid(layout: &Layout) -> Option<&'static str> {
    let names = layout.names();
    let unique: BTreeSet<&str> = names.iter().map(String::as_str).collect();
    if names.is_empty() || names.len() > MAX_COLUMNS {
        Some("layout_columns")
    } else if unique.len() != names.len()
        || names
            .iter()
            .any(|n| n.trim().is_empty() || n.chars().count() > MAX_COLUMN)
        // Two names Trino would write the same.
        || column_names(&names).iter().collect::<BTreeSet<_>>().len() != names.len()
    {
        Some("layout_column_names")
    } else {
        crate::files_layouts_check::invalid(layout)
    }
}

/// What a landed file's name suggests: its series (and part, the same for
/// a text file), and a name pattern with the date it carries, if any.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Suggestion {
    pub series: String,
    pub part: String,
    pub pattern: String,
}

/// The series a file's name suggests: its stem without a date, made a
/// plain name; the pattern its name with the date as a token.
#[must_use]
pub fn suggest(name: &str) -> Suggestion {
    let tokens = [(10, "{yyyy-mm-dd}"), (8, "{yyyymmdd}"), (7, "{yyyy-mm}")];
    let mut pattern = name.to_string();
    'found: for (width, token) in tokens {
        for start in 0..name.len().saturating_sub(width - 1) {
            let Some(slice) = name.get(start..start + width) else {
                continue;
            };
            let candidate = format!("{}{token}{}", &name[..start], &name[start + width..]);
            let Some(p) = NamePattern::parse(&candidate) else {
                continue;
            };
            if slice.bytes().next().is_some_and(|b| b.is_ascii_digit())
                && quality_files::file_date(Some(&p), name).is_some()
            {
                pattern = candidate;
                break 'found;
            }
        }
    }
    // A file in a folder under a location's prefix: the folder's names
    // lead its series' name (one folder may hold several series), and its
    // pattern keeps them.
    let (dirs, base_pattern) = pattern.rsplit_once('/').unwrap_or(("", &pattern));
    let base_name = name.rsplit('/').next().unwrap_or(name);
    let stem = base_pattern
        .split('{')
        .next()
        .unwrap_or_default()
        .split('.')
        .next()
        .unwrap_or_default()
        .to_string();
    let stem = if stem.trim_matches(['_', '-', ' ']).is_empty() {
        base_name.split('.').next().unwrap_or_default().to_string()
    } else {
        stem
    };
    let stem = if dirs.is_empty() || dirs.contains('{') {
        stem
    } else {
        format!("{}_{stem}", dirs.replace('/', "_"))
    };
    let mut series = column_names(&[stem.as_str()]).remove(0);
    if !series.starts_with(|c: char| c.is_ascii_lowercase()) {
        series = format!("s_{series}");
    }
    series.truncate(63);
    let series = series.trim_end_matches('_').to_string();
    Suggestion {
        part: series.clone(),
        series,
        pattern,
    }
}

/// The part a workbook's sheet suggests: its name made a plain name.
#[must_use]
pub fn part_of_sheet(sheet: &str) -> String {
    let mut part = column_names(&[sheet]).remove(0);
    if !part.starts_with(|c: char| c.is_ascii_lowercase()) {
        part = format!("s_{part}");
    }
    part.truncate(63);
    part.trim_end_matches('_').to_string()
}

/// A saved layout, as the explorer shows it.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Saved {
    pub series: String,
    pub part: String,
    pub folder: String,
    /// The series' name pattern; empty: every file of the folder.
    pub pattern: Option<String>,
    /// [`quality_files::Layout`] as JSON: each item's value and whether it
    /// was detected (with its confidence) or confirmed (by whom, when).
    #[schema(value_type = Object)]
    pub layout: serde_json::Value,
    pub fingerprint: String,
    /// Each column's Trino name, in the layout's order.
    pub columns: Vec<String>,
    pub detected_from: Option<String>,
    pub saved_by: String,
    /// That account's e-mail, when the platform's accounts say.
    pub saved_by_email: Option<String>,
    #[schema(value_type = String, format = DateTime)]
    pub saved_at: DateTime<Utc>,
}

type Row = (
    String,
    String,
    String,
    Option<String>,
    sqlx::types::Json<serde_json::Value>,
    String,
    Option<String>,
    String,
    DateTime<Utc>,
);

/// The layouts saved on `source`, by series and part.
pub async fn saved(pool: &PgPool, source: &str) -> Result<Vec<Saved>, sqlx::Error> {
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT series, part, folder, pattern, layout, fingerprint, detected_from,
                saved_by, saved_at
           FROM quality.source_file_layouts WHERE source = $1 ORDER BY series, part",
    )
    .bind(source)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(series, part, folder, pattern, layout, fingerprint, detected_from, by, at)| {
                let columns = serde_json::from_value::<Layout>(layout.0.clone())
                    .map(|l| column_names(&l.names()))
                    .unwrap_or_default();
                Saved {
                    series,
                    part,
                    folder,
                    pattern,
                    layout: layout.0,
                    fingerprint,
                    columns,
                    detected_from,
                    saved_by: by,
                    saved_by_email: None,
                    saved_at: at,
                }
            },
        )
        .collect())
}

/// One part's layout and where its files land.
#[derive(Debug, Clone)]
pub struct PartLayout {
    pub folder: String,
    pub pattern: Option<String>,
    pub layout: Layout,
    pub fingerprint: String,
}

/// The layout of `series.part` on `source`, if saved (and readable).
pub async fn part(
    pool: &PgPool,
    source: &str,
    series: &str,
    part: &str,
) -> Result<Option<PartLayout>, sqlx::Error> {
    let row: Option<(String, Option<String>, sqlx::types::Json<Layout>, String)> = sqlx::query_as(
        "SELECT folder, pattern, layout, fingerprint FROM quality.source_file_layouts
              WHERE source = $1 AND series = $2 AND part = $3",
    )
    .bind(source)
    .bind(series)
    .bind(part)
    .fetch_optional(pool)
    .await?;
    Ok(
        row.map(|(folder, pattern, layout, fingerprint)| PartLayout {
            folder,
            pattern,
            layout: layout.0,
            fingerprint,
        }),
    )
}

/// A layout to save.
#[derive(Debug)]
pub struct ToSave<'a> {
    pub source: &'a str,
    pub series: &'a str,
    pub part: &'a str,
    pub folder: &'a str,
    pub pattern: Option<&'a str>,
    pub layout: &'a Layout,
    pub detected_from: Option<&'a str>,
    pub saved_by: &'a str,
}

/// Saves a part's layout; `true` when it replaced one.
pub async fn save(tx: &mut Transaction<'_, Postgres>, s: &ToSave<'_>) -> Result<bool, sqlx::Error> {
    let fingerprint = crate::files::layout_fingerprint(s.layout);
    let replaced: bool = sqlx::query_scalar(
        "INSERT INTO quality.source_file_layouts
            (source, series, part, folder, pattern, layout, fingerprint, detected_from, saved_by)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
         ON CONFLICT (source, series, part) DO UPDATE
            SET folder = EXCLUDED.folder, pattern = EXCLUDED.pattern,
                layout = EXCLUDED.layout, fingerprint = EXCLUDED.fingerprint,
                detected_from = EXCLUDED.detected_from, saved_by = EXCLUDED.saved_by,
                saved_at = now()
         RETURNING (xmax <> 0)",
    )
    .bind(s.source)
    .bind(s.series)
    .bind(s.part)
    .bind(s.folder)
    .bind(s.pattern)
    .bind(sqlx::types::Json(s.layout))
    .bind(&fingerprint)
    .bind(s.detected_from)
    .bind(s.saved_by)
    .fetch_one(&mut **tx)
    .await?;
    Ok(replaced)
}

/// What every saved layout of `source` comes to, for its catalog's
/// fingerprint: each part's folder, pattern and layout fingerprint.
pub async fn digest(pool: &PgPool, source: &str) -> Result<String, sqlx::Error> {
    let rows: Vec<(String, String, String, String)> = sqlx::query_as(
        "SELECT series, part, folder, fingerprint FROM quality.source_file_layouts
          WHERE source = $1 ORDER BY series, part",
    )
    .bind(source)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|(s, p, f, fp)| format!("{s}.{p}@{f}:{fp}"))
        .collect::<Vec<_>>()
        .join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn column_names_are_plain_unique_and_never_the_platform_s() {
        assert_eq!(
            column_names(&["Número Documento", "valor", "VALOR", "", "1er nombre", "_x"]),
            [
                "numero_documento",
                "valor",
                "valor_2",
                "col_4",
                "c_1er_nombre",
                "x"
            ]
        );
    }

    #[test]
    fn a_sheet_suggests_its_part() {
        assert_eq!(part_of_sheet("Reporte con título"), "reporte_con_titulo");
        assert_eq!(part_of_sheet("2026"), "c_2026");
    }

    #[test]
    fn a_file_in_a_folder_suggests_a_series_named_by_it() {
        assert_eq!(
            suggest("serie/movimientos_2026-12-01.csv"),
            Suggestion {
                series: "serie_movimientos".into(),
                part: "serie_movimientos".into(),
                pattern: "serie/movimientos_{yyyy-mm-dd}.csv".into()
            }
        );
        assert_eq!(suggest("a.b/c d/x.csv").series, "a_b_c_d_x");
        assert_eq!(suggest("a.b/c d/x.csv").pattern, "a.b/c d/x.csv");
    }

    #[test]
    fn a_name_suggests_its_series_and_its_date_pattern() {
        assert_eq!(
            suggest("movimientos_20261220.csv"),
            Suggestion {
                series: "movimientos".into(),
                part: "movimientos".into(),
                pattern: "movimientos_{yyyymmdd}.csv".into()
            }
        );
        assert_eq!(
            suggest("ventas_2026-12-20.txt").pattern,
            "ventas_{yyyy-mm-dd}.txt"
        );
        assert_eq!(suggest("Maestro Clientes.csv").series, "maestro_clientes");
        assert_eq!(
            suggest("Maestro Clientes.csv").pattern,
            "Maestro Clientes.csv"
        );
        assert_eq!(suggest("20261220.csv").series, "c_20261220");
        let real = suggest("Clientes Bogotá Año 2026 (copia).csv");
        assert_eq!(real.series, "clientes_bogota_ano_2026_copia");
        assert_eq!(real.pattern, "Clientes Bogotá Año 2026 (copia).csv");
        assert_eq!(
            suggest("Movimientos Año 2026-12-01 (1).csv").pattern,
            "Movimientos Año {yyyy-mm-dd} (1).csv"
        );
    }

    proptest! {
        #[test]
        fn every_suggested_series_is_a_valid_name(n in "[A-Za-z0-9._ ()ñÑáéíóúÁÉÍÓÚüç数-]{1,40}") {
            let s = suggest(&n);
            prop_assert!(crate::source::valid_name(&s.series), "{n:?} → {s:?}");
        }

        #[test]
        fn column_names_stay_unique(v in proptest::collection::vec("[A-Za-z_ 0-9]{0,6}", 1..12)) {
            let names: Vec<&str> = v.iter().map(String::as_str).collect();
            let out = column_names(&names);
            let set: BTreeSet<&String> = out.iter().collect();
            prop_assert_eq!(set.len(), out.len());
            prop_assert!(out.iter().all(|n| !n.starts_with('_') && !n.is_empty()));
        }
    }
}

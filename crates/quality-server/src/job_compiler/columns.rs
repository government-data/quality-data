//! Which listed source columns an extract reads (decision 0090, ruling
//! 68). Trino lowercases every name, so a mapping's `column` matches the
//! listing ignoring case, and the listed (Trino's) name is the one used.

use quality::mapping::{same_name, Mapping};
use quality_rules_trino::SourceWindow;

/// The listed columns the mapping reads, in the listing's order.
pub(super) fn mapped(mapping: &Mapping, listed: Vec<(String, String)>) -> Vec<(String, String)> {
    listed
        .into_iter()
        .filter(|(n, _)| {
            mapping
                .fields
                .values()
                .any(|f| same_name(&f.value.column, n))
        })
        .collect()
}

/// The source's own spelling of a listed column: the mapping's.
pub(super) fn source_name<'a>(mapping: &'a Mapping, listed: &str) -> Option<&'a str> {
    mapping
        .fields
        .values()
        .map(|f| f.value.column.as_str())
        .find(|c| same_name(c, listed))
}

/// The listed columns with the source's own spelling and their types.
pub(super) fn spelled(
    mapping: &Mapping,
    columns: &[(String, String)],
) -> Vec<quality_rules_trino::SourceColumn> {
    columns
        .iter()
        .map(|(listed, ty)| quality_rules_trino::SourceColumn {
            source: source_name(mapping, listed).unwrap_or(listed).to_owned(),
            listed: listed.clone(),
            ty: ty.clone(),
        })
        .collect()
}

/// An `upsert`'s version column as the source lists it (decision 0109):
/// SQL Server's `rowversion` (Trino lists it as `varbinary`) by the
/// mapping's spelling, or an integer by Trino's name; refused when it is
/// not listed or neither.
pub(super) fn counter<'a>(
    listed: &'a [(String, String)],
    version: &'a str,
    driver: Option<&str>,
) -> Result<quality_rules_trino::Counter<'a>, &'static str> {
    let (name, ty) = listed
        .iter()
        .find(|(n, _)| same_name(version, n))
        .ok_or("version_column_not_listed")?;
    let ty = ty.to_ascii_lowercase();
    if ty.starts_with("varbinary") && driver == Some("sqlserver") {
        return Ok(quality_rules_trino::Counter::RowVersion { source: version });
    }
    let integer = ["tinyint", "smallint", "integer", "bigint"].contains(&ty.as_str())
        || (ty.starts_with("decimal(") && ty.ends_with(",0)"));
    if integer {
        Ok(quality_rules_trino::Counter::Increasing { listed: name })
    } else {
        Err("version_column_not_a_counter")
    }
}

/// The record key's first column, if the source lists it as an integer
/// (text keys are never split, point 9).
pub(super) fn split_key<'a>(mapping: &Mapping, columns: &'a [(String, String)]) -> Option<&'a str> {
    let field = mapping.key.first()?;
    let column = &mapping.fields.get(field)?.value.column;
    let (name, ty) = columns.iter().find(|(n, _)| same_name(column, n))?;
    let ty = ty.to_ascii_lowercase();
    let integer = ["tinyint", "smallint", "integer", "bigint"].contains(&ty.as_str())
        || (ty.starts_with("decimal(") && ty.ends_with(",0)"));
    integer.then_some(name.as_str())
}

/// The mapping's window on its source column as the source lists it
/// (decision 0100): refused when the extract does not read that column, or
/// the source gives it a type that is neither a date nor a timestamp.
pub(super) fn window<'a>(
    mapping: &Mapping,
    columns: &'a [(String, String)],
) -> Result<Option<SourceWindow<'a>>, &'static str> {
    let Some((column, days)) = mapping.window_column() else {
        return Ok(None);
    };
    let (name, ty) = columns
        .iter()
        .find(|(n, _)| same_name(column, n))
        .ok_or("window_column_not_listed")?;
    let ty = ty.to_ascii_lowercase();
    if ty != "date" && !ty.starts_with("timestamp") {
        return Err("window_column_not_a_date");
    }
    Ok(Some(SourceWindow {
        column: name,
        days,
        also: &[],
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed() -> Vec<(String, String)> {
        [
            ("loanid", "bigint"),
            ("amount", "decimal(12,2)"),
            ("note", "varchar"),
        ]
        .iter()
        .map(|(n, t)| ((*n).to_string(), (*t).to_string()))
        .collect()
    }

    #[test]
    fn a_mixed_case_mapping_keeps_every_column_with_trinos_names() {
        let m = Mapping::parse(
            "dataset: loans\nsource: loans\nkey: [Id]\nfields:\n  \
             Id: { column: LoanId, type: number }\n  \
             Amount: { column: AMOUNT, type: number }\n",
        )
        .unwrap();
        let columns = mapped(&m, listed());
        assert_eq!(
            columns,
            [
                ("loanid".to_string(), "bigint".to_string()),
                ("amount".to_string(), "decimal(12,2)".to_string())
            ]
        );
        assert_eq!(split_key(&m, &columns), Some("loanid"));
    }

    #[test]
    fn a_version_column_is_a_rowversion_or_an_integer() {
        use quality_rules_trino::Counter;
        let listed = vec![
            ("rv".to_string(), "varbinary".to_string()),
            ("seq".to_string(), "bigint".to_string()),
            ("note".to_string(), "varchar".to_string()),
        ];
        assert_eq!(
            counter(&listed, "RV", Some("sqlserver")),
            Ok(Counter::RowVersion { source: "RV" })
        );
        assert_eq!(
            counter(&listed, "rv", Some("postgres")),
            Err("version_column_not_a_counter")
        );
        assert_eq!(
            counter(&listed, "Seq", Some("postgres")),
            Ok(Counter::Increasing { listed: "seq" })
        );
        assert_eq!(
            counter(&listed, "note", None),
            Err("version_column_not_a_counter")
        );
        assert_eq!(
            counter(&listed, "x", None),
            Err("version_column_not_listed")
        );
    }

    #[test]
    fn a_window_filters_the_listed_date_or_timestamp_column() {
        let yaml = |ty: &str| {
            format!(
                "dataset: tx\nsource: tx\nfrom: {{ source: dev, table: dbo.tx, \
                 window: {{ field: Day, days: 365 }} }}\nfields:\n  \
                 Id: {{ column: Id, type: number }}\n  \
                 Day: {{ column: FechaProceso, type: {ty} }}\n"
            )
        };
        let m = Mapping::parse(&yaml("date")).unwrap();
        let listed = |ty: &str| vec![("fechaproceso".to_string(), ty.to_string())];
        for ty in ["date", "timestamp(7)", "timestamp(3) with time zone"] {
            let columns = listed(ty);
            let w = window(&m, &columns).unwrap().unwrap();
            assert_eq!((w.column, w.days), ("fechaproceso", 365), "{ty}");
        }
        assert_eq!(
            window(&m, &listed("varchar(10)")),
            Err("window_column_not_a_date")
        );
        assert_eq!(window(&m, &[]), Err("window_column_not_listed"));
        let none = Mapping::parse(
            "dataset: tx\nsource: tx\nfields:\n  Id: { column: Id, type: number }\n",
        )
        .unwrap();
        assert_eq!(window(&none, &[]), Ok(None));
    }
}

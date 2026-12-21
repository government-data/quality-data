//! What a cut reads across its loads, as the compiled statements take it:
//! an incremental cut's days (decision 0109) or a files cut's loaded files
//! (decision 0114, amended 2026-12-21).

use quality::bundle_api::CompileRefused;

/// An incremental cut's pieces as Trino reads them (decision 0109), or a
/// files cut's loaded files (decision 0114, amended 2026-12-21).
pub(crate) struct Pieces {
    days: Vec<quality_rules_trino::Piece>,
    files: Option<Vec<quality_rules_trino::FilePiece>>,
}

/// An incremental cut's pieces as Trino reads them (decision 0109).
pub(crate) fn pieces_of(
    a: Option<&quality::job_inputs::AcrossFacts>,
) -> Result<Option<Pieces>, CompileRefused> {
    let Some(a) = a else {
        return Ok(None);
    };
    let date = |d: chrono::NaiveDate| {
        quality_rules_trino::Cut::parse(&d.format("%Y-%m-%d").to_string())
            .map_err(|_| CompileRefused("internal"))
    };
    let days = a
        .pieces
        .iter()
        .map(|p| {
            Ok(quality_rules_trino::Piece {
                cut: date(p.cut)?,
                load: p.load.clone(),
                first: date(p.first)?,
                until: date(p.until)?,
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let files = a
        .files
        .as_ref()
        .map(|fs| {
            fs.iter()
                .map(|f| {
                    Ok(quality_rules_trino::FilePiece {
                        cut: date(f.cut)?,
                        load: f.load.clone(),
                        file: f.file.clone(),
                        order: f.order,
                    })
                })
                .collect::<Result<Vec<_>, CompileRefused>>()
        })
        .transpose()?;
    Ok(Some(Pieces { days, files }))
}

/// The window an incremental cut is read across, over its `pieces`.
pub(crate) fn window_of<'a>(
    a: Option<&'a quality::job_inputs::AcrossFacts>,
    pieces: Option<&'a Pieces>,
) -> Option<quality_jobs::Window<'a>> {
    let a = a?;
    let pieces = pieces?;
    Some(quality_jobs::Window {
        field: &a.field,
        column: &a.column,
        pieces: &pieces.days,
        key_fields: &a.key_fields,
        key_columns: &a.key_columns,
        deletions: a.deletions,
        files: pieces.files.as_deref(),
    })
}

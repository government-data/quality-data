//! What is proposed per table: the key's fields, accuracy's pairs,
//! timeliness, and the owners' dashboard link.

use quality_columns::{words, ColumnClass, ColumnName, Role};
use quality_dimensions::{Catalog, Target};
use quality_rules_model::Dimension;

use crate::options::{Options, OWNER_MATCH};
use crate::output::{AccuracyPair, ColumnProposal, OwnersLink, TableProposal, TimelinessProposal};

pub(crate) fn complete(
    columns: Vec<ColumnProposal>,
    catalog: &Catalog,
    options: &Options,
) -> TableProposal {
    TableProposal {
        key: columns
            .iter()
            .filter(|c| c.in_key)
            .map(|c| c.field.clone())
            .collect(),
        accuracy: accuracy(&columns, catalog),
        timeliness: timeliness(&columns, catalog),
        owners_dashboard: owners(&columns, options),
        columns,
    }
}

/// An income and an expense amount, the totals first, when the catalog
/// proposes accuracy for their class.
fn accuracy(columns: &[ColumnProposal], catalog: &Catalog) -> Vec<AccuracyPair> {
    let pick = |kind: &[&str]| {
        let of_kind: Vec<&ColumnProposal> = columns
            .iter()
            .filter(|c| catalog.proposes(Dimension::Accuracy, Target::Class(c.class)))
            .filter(|c| ColumnName::new(&c.column).contains_any(kind))
            .collect();
        of_kind
            .iter()
            .find(|c| {
                let n = ColumnName::new(&c.column);
                n.has_part(words::TOTAL_PART) || n.contains_any(words::TOTAL)
            })
            .or(of_kind.first())
            .map(|c| c.field.clone())
    };
    match (pick(words::INCOME), pick(words::EXPENSE)) {
        (Some(income), Some(expenses)) => vec![AccuracyPair { income, expenses }],
        _ => Vec::new(),
    }
}

/// The update date with every field whose value expires, and every field
/// of a class the catalog measures for timeliness.
fn timeliness(columns: &[ColumnProposal], catalog: &Catalog) -> Option<TimelinessProposal> {
    let date = columns.iter().find(|c| c.has_role(Role::Updated))?;
    let entry = catalog.entry(Dimension::Timeliness, Target::Class(ColumnClass::Updated))?;
    let fields = columns
        .iter()
        .filter(|c| c.field != date.field)
        .filter(|c| c.expires || catalog.proposes(Dimension::Timeliness, Target::Class(c.class)))
        .map(|c| c.field.clone())
        .collect();
    Some(TimelinessProposal {
        date: date.field.clone(),
        fields,
        default_days: entry.default_days.unwrap_or(0),
    })
}

/// The column named as the owners' directory registers an owner code's
/// field (`names`, compared without case nor separators): none registered
/// or none so named, nothing (never a column only because its values look
/// like the keys). Several so named: the one whose sampled values meet the
/// keys (at least [`OWNER_MATCH`]) first, then the name registered first,
/// then the higher share.
fn owners(columns: &[ColumnProposal], options: &Options) -> Option<OwnersLink> {
    let dir = options.owners.as_ref()?;
    let wanted: Vec<String> = dir.names.iter().map(|n| plain(n)).collect();
    let share = |c: &ColumnProposal| {
        dir.matches
            .iter()
            .find(|m| m.column == c.column)
            .map_or(0.0, |m| m.share)
    };
    let best = columns
        .iter()
        .filter_map(|c| {
            let rank = wanted
                .iter()
                .position(|w| !w.is_empty() && (*w == plain(&c.field) || *w == plain(&c.column)))?;
            Some((rank, share(c), c))
        })
        .max_by(|(ra, sa, _), (rb, sb, _)| {
            (*sa >= OWNER_MATCH)
                .cmp(&(*sb >= OWNER_MATCH))
                .then_with(|| rb.cmp(ra))
                .then_with(|| sa.total_cmp(sb))
        })?;
    Some(OwnersLink {
        reference: dir.reference.clone(),
        field: best.2.field.clone(),
    })
}

/// A name compared without case nor separators (`Cod_Asesor` = `codasesor`).
fn plain(name: &str) -> String {
    name.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

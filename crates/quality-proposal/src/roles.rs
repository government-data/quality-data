//! The roles proposed for a table's fields, calibrated against Confiar
//! (decision 0111, "Confiar against these defaults"):
//!
//! - identity roles (`document_number`, `document_type`, `display_name`)
//!   and `entity` skip other people (references, relatives, partners,
//!   employers, counterparties);
//! - `drift` goes to income, assets, liabilities, salary and value
//!   amounts, only the totals when the table has totals (a name that is
//!   the word itself, `Salario`, `Valor`, counts too); one
//!   `outlier_amount`, the first income total, else the first value;
//! - `dimension` on codes (grouping and owner codes), never on names;
//! - one-holder roles (`updated`, `segment`, `document_type`,
//!   `document_number`, `active`) to the first column that looks like it;
//! - `active` offered unchecked: it needs its values;
//! - `owner` is never a role here: the owners' link is the table's
//!   `owners_dashboard` (decision 0112).

use quality_columns::{words, ColumnClass as C, ColumnName, Role};

use crate::output::{ColumnProposal, RoleProposal};

/// Fills each column's roles.
pub(crate) fn assign(columns: &mut [ColumnProposal]) {
    let names: Vec<ColumnName> = columns.iter().map(|c| ColumnName::new(&c.column)).collect();
    let drift = drift_columns(columns, &names);
    let outlier = outlier_column(columns, &names);
    let mut once = Once::default();
    // The holder's document is the key's when the key is a document.
    let document = columns
        .iter()
        .position(|c| c.class == C::Document && !c.secondary && c.in_key)
        .or_else(|| {
            columns
                .iter()
                .position(|c| c.class == C::Document && !c.secondary)
        });
    for (i, c) in columns.iter_mut().enumerate() {
        let mut roles = Vec::new();
        let holder = !c.secondary;
        match c.class {
            C::Document if document == Some(i) => {
                roles.extend([Role::Entity, Role::DocumentNumber]);
            }
            C::DocumentType if holder => roles.extend(once.take(Role::DocumentType)),
            C::Name if holder => roles.push(Role::DisplayName),
            C::Updated => roles.extend(once.take(Role::Updated)),
            C::Amount => {
                if outlier == Some(i) {
                    roles.push(Role::OutlierAmount);
                }
                if drift.contains(&i) {
                    roles.push(Role::Drift);
                }
            }
            C::GroupingCode | C::OwnerCode => roles.push(Role::Dimension),
            C::Segment => roles.extend(once.take(Role::Segment)),
            _ => {}
        }
        c.roles = roles
            .into_iter()
            .map(|role| RoleProposal {
                role,
                checked: true,
            })
            .collect();
        if c.class == C::Flag && once.take(Role::Active).is_some() {
            c.roles.push(RoleProposal {
                role: Role::Active,
                checked: false,
            });
        }
    }
}

/// The roles one field at most holds, each given once.
#[derive(Debug, Default)]
struct Once(Vec<Role>);

impl Once {
    fn take(&mut self, role: Role) -> Option<Role> {
        (!self.0.contains(&role)).then(|| {
            self.0.push(role);
            role
        })
    }
}

fn total(name: &ColumnName) -> bool {
    name.has_part(words::TOTAL_PART) || name.contains_any(words::TOTAL)
}

/// The amounts whose distribution is compared cut to cut.
fn drift_columns(columns: &[ColumnProposal], names: &[ColumnName]) -> Vec<usize> {
    let candidates: Vec<usize> = (0..columns.len())
        .filter(|&i| columns[i].class == C::Amount && names[i].contains_any(words::DRIFT))
        .collect();
    let totals = candidates.iter().any(|&i| total(&names[i]));
    candidates
        .into_iter()
        .filter(|&i| !totals || total(&names[i]) || names[i].is(words::DRIFT))
        .collect()
}

/// The amount whose outliers are sought: an income total, an income, a
/// value total or the value itself, a value; the first of the first kind
/// the table has.
fn outlier_column(columns: &[ColumnProposal], names: &[ColumnName]) -> Option<usize> {
    let amount = |i: &usize| columns[*i].class == C::Amount;
    let income = |i: &usize| names[*i].contains_any(words::INCOME);
    let value = |i: &usize| names[*i].contains_any(words::VALUE);
    let all = || (0..columns.len()).filter(amount);
    all()
        .find(|i| income(i) && total(&names[*i]))
        .or_else(|| all().find(income))
        .or_else(|| all().find(|i| value(i) && (total(&names[*i]) || names[*i].is(words::VALUE))))
        .or_else(|| all().find(value))
}

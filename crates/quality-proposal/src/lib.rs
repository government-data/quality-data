//! The map form's proposal engine (decision 0111, layer c).
//!
//! [`propose`] takes a table's columns ([`ColumnFacts`]), the catalog of
//! dimensions ([`Catalog`]) and the person's choices so far ([`Options`]:
//! the key, the amounts that allow negatives, the owners' directory) and
//! answers a [`TableProposal`]: per column its field, class, types, roles
//! (calibrated against Confiar, decision 0111), measure cells and basic
//! validations (`MAP-<Field>-<check>`), and per table accuracy's pairs,
//! timeliness and the owners' dashboard link. It proposes only: nothing
//! here reads or writes a file, and nothing here knows YAML.

mod addable;
mod columns;
mod options;
mod output;
mod roles;
mod table;

use quality_columns::ColumnFacts;
use quality_dimensions::Catalog;

pub use addable::{addable, find as find_addable, Addable, Unavailable};
pub use options::{KeyMatch, Options, OwnersDirectory, OWNER_MATCH};
pub use output::validation_id;
pub use output::{
    AccuracyPair, ColumnProposal, MeasureCell, OwnersLink, RoleProposal, TableProposal,
    TimelinessProposal, Validation,
};

/// What the form proposes for `columns`.
pub fn propose(columns: &[ColumnFacts], catalog: &Catalog, options: &Options) -> TableProposal {
    let mut proposed = columns::classify_all(columns, options);
    roles::assign(&mut proposed);
    for c in &mut proposed {
        columns::cells_and_validations(c, catalog);
    }
    table::complete(proposed, catalog, options)
}

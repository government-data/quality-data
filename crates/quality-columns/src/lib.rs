//! The classes of a source column (decision 0111, layer b of the map form).
//!
//! A column comes in as [`ColumnFacts`]: its name, the type the engine
//! declares and, when a map job sampled the table, the sample's aggregates
//! ([`Sample`], never a value). [`classify`] says what the column is
//! ([`ColumnClass`]: a document number, an e-mail, an amount, a grouping
//! code…), the silver and semantic types that class maps to, and whether
//! its value expires. Nothing here knows the catalog of dimensions or the
//! files written: the proposal engine (`quality-proposal`) reads the class
//! against the catalog.
//!
//! The words that say a class live in one place ([`words`]); the name is
//! read folded (lowercase, no accents) and cut into its parts
//! ([`ColumnName`]).

mod class;
mod classify;
mod facts;
mod name;
pub mod words;

pub use class::{ColumnClass, Role, Semantic, SilverType};
pub use classify::{classify, Classified};
pub use facts::{ColumnFacts, Looks, Sample};
pub use name::{field_name, fold, ColumnName};

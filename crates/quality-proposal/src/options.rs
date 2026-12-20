//! What the person has chosen so far, which changes what is proposed.

use std::collections::BTreeSet;

/// The least share of a column's sampled values found among the owners'
/// directory's keys for the form to propose it as the owners' link.
pub const OWNER_MATCH: f64 = 0.8;

/// The choices the proposal follows.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Options {
    /// The key's columns as chosen; `None`: the engine's candidates.
    pub key: Option<Vec<String>>,
    /// The amount columns that "Allow negatives".
    pub negatives: BTreeSet<String>,
    /// The installation's owners' directory (decision 0112), if one exists.
    pub owners: Option<OwnersDirectory>,
}

/// An owners' directory and how the table's columns meet its key.
#[derive(Debug, Clone, PartialEq)]
pub struct OwnersDirectory {
    /// The `references:` entry that names the directory.
    pub reference: String,
    /// Per sampled column, the share of its values found among the keys.
    pub matches: Vec<KeyMatch>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct KeyMatch {
    pub column: String,
    pub share: f64,
}

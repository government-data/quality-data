//! What the person has chosen so far, which changes what is proposed.

use std::collections::BTreeSet;

/// The share of a column's sampled values found among the owners'
/// directory's keys from which a registered name's column is preferred to
/// another so named.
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
    /// The names a table's field holding the owner code goes by, as the
    /// directory registers them (`owners.code_fields`, decision 0112): only
    /// a column so named is proposed; none registered, nothing proposed.
    pub names: Vec<String>,
    /// Per sampled column, the share of its values found among the keys.
    pub matches: Vec<KeyMatch>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct KeyMatch {
    pub column: String,
    pub share: f64,
}

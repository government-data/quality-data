//! What an entity's own scripts govern (decision 0111): the release's
//! `catalog/governed.yaml` names the roles and the measures its scripts
//! write (Confiar: `key-fields.yaml`, `sfc-matrix.yaml`). The map form shows
//! them locked; a save that changes them is refused (`governed`). The
//! shape mirrors the sdk's check (`config-model::governed`).
//!
//! ```yaml
//! roles:
//!   names: [dimension, drift, document_number]
//!   datasets: all                 # or a list of datasets
//!   by: key-fields.yaml
//! measures:
//!   datasets: [clientes_naturales]
//!   by: sfc-matrix.yaml
//! ```

use serde::{Deserialize, Serialize};

/// The file's path in a release.
pub const PATH: &str = "catalog/governed.yaml";

/// The datasets a section covers.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
enum Datasets {
    All(String),
    Some(Vec<String>),
}

impl Datasets {
    fn covers(&self, dataset: &str) -> bool {
        match self {
            Self::All(all) => all == "all",
            Self::Some(list) => list.iter().any(|d| d == dataset),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct RolesFile {
    names: Vec<String>,
    datasets: Datasets,
    by: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct MeasuresFile {
    datasets: Datasets,
    by: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct GovernedFile {
    roles: Option<RolesFile>,
    measures: Option<MeasuresFile>,
}

/// The parsed file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Governed(GovernedFile);

/// What is governed for one dataset, as the form shows it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, utoipa::ToSchema)]
pub struct GovernedHere {
    /// The roles its scripts write, and which script.
    pub roles: Vec<String>,
    pub roles_by: Option<String>,
    /// Whether its measures are written by a script, and which.
    pub measures: bool,
    pub measures_by: Option<String>,
}

impl Governed {
    /// The file read, or why it does not read.
    pub fn parse(yaml: &str) -> Result<Self, String> {
        serde_saphyr::from_str::<GovernedFile>(yaml)
            .map(Self)
            .map_err(|e| e.to_string().lines().next().unwrap_or_default().to_string())
    }

    /// What it governs of `dataset`.
    pub fn of(&self, dataset: &str) -> GovernedHere {
        let roles = self.0.roles.as_ref().filter(|r| r.datasets.covers(dataset));
        let measures = self
            .0
            .measures
            .as_ref()
            .filter(|m| m.datasets.covers(dataset));
        GovernedHere {
            roles: roles.map(|r| r.names.clone()).unwrap_or_default(),
            roles_by: roles.map(|r| r.by.clone()),
            measures: measures.is_some(),
            measures_by: measures.map(|m| m.by.clone()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_section_covers_all_or_its_datasets() {
        let g = Governed::parse(
            "roles: { names: [drift], datasets: all, by: key-fields.yaml }\n\
             measures: { datasets: [b], by: sfc-matrix.yaml }\n",
        )
        .unwrap();
        let a = g.of("a");
        assert_eq!(a.roles, ["drift"]);
        assert!(!a.measures);
        assert!(g.of("b").measures);
        assert!(Governed::parse("other: 1\n").is_err());
        assert_eq!(Governed::default().of("a"), GovernedHere::default());
    }
}

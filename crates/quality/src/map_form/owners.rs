//! The «Tablero de {{owners}}» control (decisions 0111 and 0112): offered
//! only when the installation has an owners' directory that registers the
//! names an owner code's field goes by (its mapping's `owners.code_fields`)
//! and the table has a column so named (the proposal's `owners_dashboard`):
//! a table with none, or an installation that registered none, gets no
//! control (a column is never proposed only because its sampled values
//! look like the directory's keys: short numeric codes meet them by
//! chance). The fields that may be linked are the table's text codes. The
//! link itself is written by `crate::owners_dashboard::with_link`.

use axum::http::StatusCode;
use quality_columns::{ColumnClass, SilverType};
use quality_proposal::{KeyMatch, OwnersDirectory, TableProposal};

use super::dto::ProposedOwnersOut;
use super::Refused;
use crate::draft_api::DraftCatalog;
use crate::mapping::Mapping;

/// The owners' directory among `main`'s mappings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Directory {
    pub dataset: String,
    pub key: String,
    /// The names an owner code's field goes by (`owners.code_fields`).
    pub code_fields: Vec<String>,
}

/// The owners' directory among `main`'s mappings.
pub async fn directory(catalog: &dyn DraftCatalog) -> Result<Option<Directory>, Refused> {
    let all = catalog.mappings().await.map_err(|e| {
        tracing::error!("map form: catalog: {e}");
        Refused::new(
            StatusCode::SERVICE_UNAVAILABLE,
            crate::refusal::catalog_code(&e),
        )
    })?;
    let parsed: Vec<(String, Mapping)> = all
        .unwrap_or_default()
        .into_iter()
        .filter_map(|m| Mapping::parse(&m.yaml).ok().map(|p| (m.dataset, p)))
        .collect();
    Ok(parsed
        .iter()
        .find(|(_, m)| m.is_owners_directory())
        .and_then(|(d, m)| {
            Some(Directory {
                dataset: d.clone(),
                key: m.key.first()?.clone(),
                code_fields: m
                    .owners
                    .as_ref()
                    .map(|o| o.code_fields.clone())
                    .unwrap_or_default(),
            })
        }))
}

/// The refusal of a field not registered as an owner code's field: 422
/// `owners_field_not_registered`, naming the field (`field`, also first
/// in `detail`) and the names registered (`registered`, none when the
/// directory registers none).
pub fn not_registered(field: &str, registered: &[String]) -> Refused {
    Refused::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        crate::owners_dashboard::NOT_REGISTERED,
    )
    .with(field)
    .naming(serde_json::json!({ "field": field, "registered": registered }))
}

/// The directory as the proposal reads it: `dir`'s dataset (the
/// reference's name a link would add), the names it registers for an
/// owner code's field and, per column of `profile` counted against its
/// keys, the share of its non-empty sampled values that are one (none
/// when the map counted none). None when it registers no name: then the
/// form offers no link.
pub fn matches(
    profile: &crate::proposal::TableProfile,
    dir: &Directory,
) -> Option<OwnersDirectory> {
    if dir.code_fields.is_empty() {
        return None;
    }
    let matches: Vec<KeyMatch> = profile
        .columns
        .iter()
        .filter_map(|c| {
            let keys = c.owner_keys?;
            let filled = profile.sampled.saturating_sub(c.empty);
            (filled > 0).then(|| KeyMatch {
                column: c.name.clone(),
                // Counts of a sample: far below f64's exact range.
                #[allow(clippy::cast_precision_loss)]
                share: keys as f64 / filled as f64,
            })
        })
        .collect();
    Some(OwnersDirectory {
        reference: dir.dataset.clone(),
        names: dir.code_fields.clone(),
        matches,
    })
}

/// The classes a field linked to the owners' directory may have: codes.
const LINKABLE: [ColumnClass; 3] = [
    ColumnClass::OwnerCode,
    ColumnClass::GroupingCode,
    ColumnClass::Document,
];

/// The control for `p`, given the directory (`None`: no control, nor
/// when the sample found no column joining the directory).
pub fn control(p: &TableProposal, directory: Option<&str>) -> Option<ProposedOwnersOut> {
    let directory = directory?;
    let proposed = p.owners_dashboard.as_ref()?;
    let mut candidates: Vec<&quality_proposal::ColumnProposal> = p
        .columns
        .iter()
        .filter(|c| c.silver == SilverType::Text && LINKABLE.contains(&c.class))
        .collect();
    // Owner codes first: the likeliest link.
    candidates.sort_by_key(|c| c.class != ColumnClass::OwnerCode);
    let mut candidates: Vec<String> = candidates.into_iter().map(|c| c.field.clone()).collect();
    // The proposed field is always one to choose: a column whose values
    // joined the directory but that reads as another class would
    // otherwise be chosen without showing in the list.
    if !candidates.contains(&proposed.field) {
        candidates.insert(0, proposed.field.clone());
    }
    Some(ProposedOwnersOut {
        directory: directory.to_string(),
        proposed: Some(proposed.field.clone()),
        candidates,
    })
}

#[cfg(test)]
#[path = "owners_tests.rs"]
mod tests;

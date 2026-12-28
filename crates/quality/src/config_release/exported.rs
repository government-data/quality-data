//! The release import's third version (decision 0111, point 6): what was
//! last exported. A file the release brings as it was before an edit made
//! here, while `main` holds the edit exactly as exported, is an export the
//! entity has not merged yet: listed beside the draft's conflicts as
//! `exported`, the installation's file kept, so a release never undoes a
//! form edit silently. A release that brings the edit (release = `main`)
//! lists nothing, and the dataset leaves "Cambios por exportar".

use std::collections::BTreeMap;

use super::flow::{FlowError, ReleaseCatalog};
use super::{Conflict, ReleaseStore, Submission};
use crate::config_export::{repo_path, sha256, text_of, Files};

/// Each dataset's files on `config/upstream` before the release is written
/// there: the release last written, the base of the three-way comparison.
pub(super) async fn before(
    catalog: &dyn ReleaseCatalog,
    s: &Submission,
) -> Result<BTreeMap<String, Files>, FlowError> {
    let mut out = BTreeMap::new();
    for d in &s.datasets {
        if let Some(files) = catalog.files_at(super::flow::UPSTREAM, &d.dataset).await? {
            out.insert(d.dataset.clone(), files);
        }
    }
    Ok(out)
}

/// The `exported` entries to add to `conflicts` for the release `s`.
pub(super) async fn notes(
    catalog: &dyn ReleaseCatalog,
    store: &ReleaseStore,
    s: &Submission,
    base: &BTreeMap<String, Files>,
    conflicts: &[Conflict],
) -> Result<Vec<Conflict>, FlowError> {
    let mut out = Vec::new();
    for d in &s.datasets {
        let Some(base) = base.get(&d.dataset) else {
            continue;
        };
        let exported = store.exported(&d.dataset).await?;
        if exported.is_empty() {
            continue;
        }
        let Some(main) = catalog.files_at("main", &d.dataset).await? else {
            continue;
        };
        let release: Files = (
            d.mapping.clone(),
            d.rules
                .iter()
                .map(|r| (r.file.clone(), r.yaml.clone()))
                .collect(),
        );
        let mut names = vec!["mapping".to_string()];
        names.extend(main.1.iter().map(|(f, _)| f.clone()));
        for file in names {
            let (Some(on_main), on_release) = (text_of(&main, &file), text_of(&release, &file))
            else {
                continue;
            };
            let as_exported = exported.get(&repo_path(&d.dataset, &file)) == Some(&sha256(on_main));
            let listed = conflicts
                .iter()
                .any(|c| c.dataset == d.dataset && c.file == file);
            if as_exported
                && !listed
                && on_release != Some(on_main)
                && on_release == text_of(base, &file)
            {
                out.push(Conflict {
                    dataset: d.dataset.clone(),
                    file,
                    exported: true,
                });
            }
        }
    }
    Ok(out)
}

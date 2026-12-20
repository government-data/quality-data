//! An entity's file over the defaults: by dimension and target, alerts by
//! check and texts by name, the entity's entry replaces quality's; `~` removes it.

use crate::file::CatalogFile;

/// `over` laid on `base`.
pub fn merge(mut base: CatalogFile, over: CatalogFile) -> CatalogFile {
    for (into, from) in base.sections_mut().into_iter().zip(over.sections()) {
        for (target, entry) in from {
            into.insert(*target, entry.clone());
        }
    }
    base.alerts.extend(over.alerts);
    base.texts.extend(over.texts);
    base
}

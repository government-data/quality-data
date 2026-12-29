//! An entity's configuration releases (core decision 0096) over the
//! module's Dolt catalog and PostgreSQL: the quality module's
//! [`ReleaseCatalog`] on [`DoltSnapshots`], and the compile check of `main`
//! once per module version. The agent's side (receiving a release) is the
//! module's `configuration:` part (decision 0107, step 3).

use std::sync::Arc;

use quality::catalog::{DatasetMapping, DATABASE};
use quality::config_release::flow::{self, Landing, ReleaseCatalog};
use quality::config_release::{Conflict, ReleaseStore, Submission};
use quality_store::catalog_dolt::{DatasetImport, FileConflict, Merged};
use quality_store::PgPool;

use crate::catalog_wiring::DoltSnapshots;

fn landing(m: Merged) -> Landing {
    match m {
        Merged::Merged(commit) => Landing::Main(commit),
        Merged::Conflicts(tables) => Landing::Conflicts(tables),
        Merged::Stale | Merged::NotFound => Landing::NotFound,
    }
}

fn conflict(c: FileConflict) -> Conflict {
    Conflict {
        dataset: c.dataset,
        file: c.file,
        exported: false,
    }
}

#[async_trait::async_trait]
impl ReleaseCatalog for DoltSnapshots {
    async fn mappings(&self) -> Result<Vec<DatasetMapping>, String> {
        let m = self.0.mappings(DATABASE).await.map_err(|e| e.to_string())?;
        Ok(m.into_iter()
            .map(|(dataset, yaml)| DatasetMapping { dataset, yaml })
            .collect())
    }

    async fn files_at(
        &self,
        reference: &str,
        dataset: &str,
    ) -> Result<Option<(String, Vec<(String, String)>)>, String> {
        let files = self
            .0
            .files_at(DATABASE, reference, dataset)
            .await
            .map_err(|e| e.to_string())?;
        Ok(files.map(|f| (f.mapping, f.rules)))
    }

    async fn files_at_commit(
        &self,
        commit: &str,
        dataset: &str,
    ) -> Result<Option<(String, Vec<(String, String)>)>, String> {
        let files = self
            .0
            .files_at_commit(DATABASE, commit, dataset)
            .await
            .map_err(|e| e.to_string())?;
        Ok(files.map(|f| (f.mapping, f.rules)))
    }

    async fn source_document_at(
        &self,
        reference: &str,
        source: &str,
    ) -> Result<Option<String>, String> {
        self.0
            .source_document_at(DATABASE, reference, source)
            .await
            .map_err(|e| e.to_string())
    }

    async fn upstream_reset(&self, commit: &str, expected: &str) -> Result<bool, String> {
        self.0
            .upstream_reset(DATABASE, commit, expected)
            .await
            .map_err(|e| e.to_string())
    }

    async fn commit_of(&self, reference: &str) -> Result<Option<String>, String> {
        self.0
            .branch_commit(DATABASE, reference)
            .await
            .map_err(|e| e.to_string())
    }

    async fn write_upstream(
        &self,
        s: &Submission,
        author: &str,
        message: &str,
    ) -> Result<String, String> {
        let rules: Vec<Vec<(String, String)>> = s
            .datasets
            .iter()
            .map(|d| {
                d.rules
                    .iter()
                    .map(|r| (r.file.clone(), r.yaml.clone()))
                    .collect()
            })
            .collect();
        let descriptions: Vec<Option<String>> = s
            .datasets
            .iter()
            .map(|d| {
                quality::mapping::Mapping::parse(&d.mapping)
                    .ok()
                    .and_then(|m| m.description)
            })
            .collect();
        let imports: Vec<DatasetImport<'_>> = s
            .datasets
            .iter()
            .zip(&rules)
            .zip(&descriptions)
            .map(|((d, rules), description)| DatasetImport {
                dataset: &d.dataset,
                description: description.as_deref(),
                mapping: &d.mapping,
                rules,
            })
            .collect();
        // Each declared source's loads' watch (decision 0115) and its
        // dashboard's check (decision 0116); checked
        // with the release.
        let documents: Vec<(String, String)> = s
            .sources
            .iter()
            .filter_map(|d| {
                let declared = quality::config_release::declare(d).ok()?;
                let document = declared.document()?;
                Some((declared.name, document))
            })
            .collect();
        let documents: Vec<(&str, &str)> = documents
            .iter()
            .map(|(n, b)| (n.as_str(), b.as_str()))
            .collect();
        self.0
            .write_upstream(DATABASE, &imports, &documents, author, message)
            .await
            .map_err(|e| e.to_string())
    }

    async fn snapshot(
        &self,
        reference: &str,
    ) -> Result<quality::config_release::stage_items::Snapshot, String> {
        use quality::config_release::stage_items::{Files, Snapshot};
        let snap = self
            .0
            .snapshot_at(DATABASE, reference)
            .await
            .map_err(|e| e.to_string())?;
        Ok(Snapshot {
            datasets: snap
                .datasets
                .into_iter()
                .map(|(d, mapping, rules)| {
                    let files = Files {
                        mapping,
                        rules: rules.into_iter().collect(),
                    };
                    (d, files)
                })
                .collect(),
            sources: snap.sources.into_iter().collect(),
        })
    }

    async fn write_upstream_snapshot(
        &self,
        snapshot: &quality::config_release::stage_items::Snapshot,
        author: &str,
        message: &str,
    ) -> Result<String, String> {
        let rules: Vec<Vec<(String, String)>> = snapshot
            .datasets
            .values()
            .map(|f| {
                f.rules
                    .iter()
                    .map(|(a, b)| (a.clone(), b.clone()))
                    .collect()
            })
            .collect();
        let descriptions: Vec<Option<String>> = snapshot
            .datasets
            .values()
            .map(|f| {
                quality::mapping::Mapping::parse(&f.mapping)
                    .ok()
                    .and_then(|m| m.description)
            })
            .collect();
        let imports: Vec<DatasetImport<'_>> = snapshot
            .datasets
            .iter()
            .zip(&rules)
            .zip(&descriptions)
            .map(|(((d, f), rules), description)| DatasetImport {
                dataset: d,
                description: description.as_deref(),
                mapping: &f.mapping,
                rules,
            })
            .collect();
        let documents: Vec<(&str, &str)> = snapshot
            .sources
            .iter()
            .map(|(n, b)| (n.as_str(), b.as_str()))
            .collect();
        self.0
            .write_upstream(DATABASE, &imports, &documents, author, message)
            .await
            .map_err(|e| e.to_string())
    }

    async fn upstream_to_main(
        &self,
        version: &str,
        author: &str,
        message: &str,
    ) -> Result<Landing, String> {
        let m = self
            .0
            .upstream_to_main(DATABASE, version, author, message)
            .await;
        m.map(landing).map_err(|e| e.to_string())
    }

    async fn release_draft(
        &self,
        version: &str,
        author: &str,
        message: &str,
    ) -> Result<(String, Vec<Conflict>), String> {
        let (commit, conflicts) = self
            .0
            .release_draft(DATABASE, version, author, message)
            .await
            .map_err(|e| e.to_string())?;
        Ok((commit, conflicts.into_iter().map(conflict).collect()))
    }

    async fn resolve(
        &self,
        version: &str,
        dataset: &str,
        file: &str,
        body: Option<&str>,
        author: &str,
    ) -> Result<Option<String>, String> {
        self.0
            .resolve_release_file(DATABASE, version, dataset, file, body, author)
            .await
            .map_err(|e| e.to_string())
    }

    async fn approve(&self, version: &str, author: &str, message: &str) -> Result<Landing, String> {
        let m = self
            .0
            .approve_release(DATABASE, version, author, message)
            .await;
        m.map(landing).map_err(|e| e.to_string())
    }

    async fn discard(&self, version: &str) -> Result<bool, String> {
        let branch = quality_store::catalog_dolt::release_branch(version);
        self.0
            .discard(DATABASE, &branch)
            .await
            .map_err(|e| e.to_string())
    }

    async fn restore(
        &self,
        version: &str,
        landed: &str,
        author: &str,
    ) -> Result<Option<String>, String> {
        self.0
            .restore_release(DATABASE, version, landed, author)
            .await
            .map_err(|e| e.to_string())
    }
}

/// `main` compiled once with this module version, in the background: the
/// first start after an update records what no longer compiles.
pub(crate) fn spawn_check(catalog: Arc<DoltSnapshots>, pool: &PgPool) {
    let store = ReleaseStore::new(pool.clone());
    tokio::spawn(async move {
        match flow::check_main(catalog.as_ref(), &store, crate::VERSION).await {
            Ok(true) => tracing::info!(version = crate::VERSION, "configuration: main checked"),
            Ok(false) => {}
            Err(e) => tracing::warn!("configuration: main's compile check: {e:?}"),
        }
    });
}

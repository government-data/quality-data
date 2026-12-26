//! The installation's catalog for the quality module (decisions 0021 and 0038):
//! its `main` for jobs, its drafts for map jobs and for people, over Dolt
//! (`quality_store::catalog_dolt`).

use quality::catalog::{Catalog, CatalogSnapshot, DatasetMapping, RulesSource};
use quality::draft_api::{Approval, DraftCatalog, DraftFiles, DraftInfo};
use quality::draft_history::{DraftCommit, DraftHistory, FileChange, MainChange};
use quality::job_map::Drafts;
use quality_store::catalog_dolt::{DatasetImport, DoltCatalog, Merged};

/// A dataset's catalog on `main`, from the catalog's Dolt database. One
/// for the whole API: its gate holds every module's operations while Dolt
/// restarts (0066, point 11).
pub(crate) struct DoltSnapshots(pub(crate) DoltCatalog);

impl DoltSnapshots {
    /// From `DOLT_URL`; `None` without it.
    pub(crate) fn from_env() -> Result<Option<std::sync::Arc<Self>>, String> {
        Ok(DoltCatalog::from_env()?.map(|c| std::sync::Arc::new(Self(c))))
    }
}

/// The catalog's files as the quality core sees them.
fn snapshot_of(f: quality_store::catalog_dolt::CatalogFiles) -> CatalogSnapshot {
    CatalogSnapshot {
        commit: f.commit,
        mapping: f.mapping,
        rules: f
            .rules
            .into_iter()
            .map(|(file, yaml)| RulesSource { file, yaml })
            .collect(),
        others: f
            .others
            .into_iter()
            .map(|(dataset, yaml)| DatasetMapping { dataset, yaml })
            .collect(),
    }
}

#[async_trait::async_trait]
impl Catalog for DoltSnapshots {
    async fn snapshot(&self, dataset: &str) -> Result<Option<CatalogSnapshot>, String> {
        let files = self
            .0
            .files(quality::catalog::DATABASE, dataset)
            .await
            .map_err(|e| e.to_string())?;
        Ok(files.map(snapshot_of))
    }

    async fn snapshot_at(
        &self,
        dataset: &str,
        commit: &str,
    ) -> Result<Option<CatalogSnapshot>, String> {
        let files = self
            .0
            .files_at_commit(quality::catalog::DATABASE, commit, dataset)
            .await
            .map_err(|e| e.to_string())?;
        Ok(files.map(snapshot_of))
    }

    async fn mappings(&self) -> Result<Vec<DatasetMapping>, String> {
        let mappings = self
            .0
            .mappings(quality::catalog::DATABASE)
            .await
            .map_err(|e| e.to_string())?;
        Ok(mappings
            .into_iter()
            .map(|(dataset, yaml)| DatasetMapping { dataset, yaml })
            .collect())
    }
}

/// A map job's proposal, published on `main` of the catalog
/// (decision 0053), unless the dataset is there.
#[async_trait::async_trait]
impl Drafts for DoltSnapshots {
    async fn publish(
        &self,
        dataset: &str,
        mapping: &str,
        rules: &[(String, String)],
    ) -> Result<Option<String>, String> {
        let database = quality::catalog::DATABASE;
        let there = self
            .0
            .files(database, dataset)
            .await
            .map_err(|e| e.to_string())?;
        if there.is_some() {
            return Ok(None);
        }
        let import = DatasetImport {
            dataset,
            description: None,
            mapping,
            rules,
        };
        self.0
            .import(
                database,
                &import,
                "Government Data map <map@government-data.invalid>",
            )
            .await
            .map(Some)
            .map_err(|e| e.to_string())
    }
}

/// A commit of the catalog as the drafts' routes show it.
fn commit(c: quality_store::catalog_dolt::DraftCommit) -> DraftCommit {
    DraftCommit {
        commit: c.commit,
        parent: c.parent,
        author: c.author,
        at: c.at,
        message: c.message,
    }
}

/// The catalog's drafts, for people to review, approve or discard.
#[async_trait::async_trait]
impl DraftCatalog for DoltSnapshots {
    async fn mappings(&self) -> Result<Option<Vec<DatasetMapping>>, String> {
        Catalog::mappings(self).await.map(Some)
    }

    async fn history(&self, branch: &str) -> Result<Option<DraftHistory>, String> {
        let history = self
            .0
            .history(quality::catalog::DATABASE, branch)
            .await
            .map_err(|e| e.to_string())?;
        Ok(history.map(|h| DraftHistory {
            base: h.base,
            commits: h.commits.into_iter().map(commit).collect(),
        }))
    }

    async fn remove_dataset(&self, dataset: &str, author: &str) -> Result<bool, String> {
        self.0
            .remove(quality::catalog::DATABASE, dataset, author)
            .await
            .map_err(|e| e.to_string())
    }

    async fn file_history(
        &self,
        dataset: &str,
        file: Option<&str>,
        limit: usize,
    ) -> Result<Vec<MainChange>, String> {
        let changes = self
            .0
            .file_history(quality::catalog::DATABASE, dataset, file, limit)
            .await
            .map_err(|e| e.to_string())?;
        Ok(changes
            .into_iter()
            .map(|c| MainChange {
                commit: commit(c.commit),
                before: c.before,
                after: c.after,
            })
            .collect())
    }

    async fn changes(
        &self,
        from: &str,
        to: &str,
        dataset: &str,
    ) -> Result<Vec<FileChange>, String> {
        let changes = self
            .0
            .changes(quality::catalog::DATABASE, from, to, dataset)
            .await
            .map_err(|e| e.to_string())?;
        Ok(changes
            .into_iter()
            .map(|c| FileChange {
                file: c.file,
                before: c.before,
                after: c.after,
            })
            .collect())
    }

    async fn list(&self, prefix: &str) -> Result<Vec<DraftInfo>, String> {
        let drafts = self
            .0
            .drafts(quality::catalog::DATABASE, prefix)
            .await
            .map_err(|e| e.to_string())?;
        Ok(drafts
            .into_iter()
            .map(|d| DraftInfo {
                branch: d.branch,
                commit: d.commit,
                author: d.author,
                at: d.at,
            })
            .collect())
    }

    async fn read(&self, branch: &str, dataset: &str) -> Result<Option<DraftFiles>, String> {
        let files = self
            .0
            .files_at(quality::catalog::DATABASE, branch, dataset)
            .await
            .map_err(|e| e.to_string())?;
        Ok(files.map(|f| DraftFiles {
            commit: f.commit,
            mapping: f.mapping,
            rules: f.rules,
        }))
    }

    async fn approve(&self, branch: &str, dataset: &str, author: &str) -> Result<Approval, String> {
        let merged = self
            .0
            .approve(
                quality::catalog::DATABASE,
                branch,
                dataset,
                author,
                &format!("catalog: approve {dataset}"),
            )
            .await
            .map_err(|e| e.to_string())?;
        Ok(match merged {
            Merged::Merged(commit) => Approval::Merged(commit),
            Merged::Conflicts(tables) => Approval::Conflicts(tables),
            Merged::Stale => Approval::Stale,
            Merged::NotFound => Approval::NotFound,
        })
    }

    async fn discard(&self, branch: &str) -> Result<bool, String> {
        self.0
            .discard(quality::catalog::DATABASE, branch)
            .await
            .map_err(|e| e.to_string())
    }

    async fn save_files(&self, edit: &quality::draft_api::FilesEdit<'_>) -> Result<String, String> {
        let at = quality_store::catalog_dolt::FilesEdit {
            branch: edit.branch,
            dataset: edit.dataset,
            files: edit.files,
            mapping: edit.mapping,
            author: edit.author,
            message: edit.message,
        };
        self.0
            .save_files(quality::catalog::DATABASE, &at)
            .await
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("{} is already there", edit.branch))
    }

    async fn save_mapping(
        &self,
        edit: &quality::draft_api::MappingEdit<'_>,
        create: bool,
    ) -> Result<quality::draft_api::FileSaved, String> {
        use quality_store::catalog_dolt::{FileSaved, MappingEdit};
        let at = MappingEdit {
            branch: edit.branch,
            dataset: edit.dataset,
            body: edit.body,
            author: edit.author,
            starts: edit.starts,
        };
        let saved = self
            .0
            .save_mapping(quality::catalog::DATABASE, &at, create)
            .await
            .map_err(|e| e.to_string())?;
        Ok(match saved {
            FileSaved::Saved(commit) => quality::draft_api::FileSaved::Saved(commit),
            FileSaved::NoDraft => quality::draft_api::FileSaved::NoDraft,
            FileSaved::NoFile => quality::draft_api::FileSaved::NoFile,
        })
    }

    async fn save_file(
        &self,
        edit: &quality::draft_api::FileEdit<'_>,
        create: bool,
    ) -> Result<quality::draft_api::FileSaved, String> {
        use quality_store::catalog_dolt::{FileEdit, FileSaved};
        let at = FileEdit {
            branch: edit.branch,
            dataset: edit.dataset,
            file: edit.file,
            body: edit.body,
            author: edit.author,
            adds: edit.adds,
            removes: edit.removes,
        };
        let saved = self
            .0
            .save_file(quality::catalog::DATABASE, &at, create)
            .await
            .map_err(|e| e.to_string())?;
        Ok(match saved {
            FileSaved::Saved(commit) => quality::draft_api::FileSaved::Saved(commit),
            FileSaved::NoDraft => quality::draft_api::FileSaved::NoDraft,
            FileSaved::NoFile => quality::draft_api::FileSaved::NoFile,
        })
    }
}

/// The sources' documents (decision 0115), on `main`.
#[async_trait::async_trait]
impl quality::load_watch::SourceDocuments for DoltSnapshots {
    async fn read(&self, source: &str) -> Result<Option<String>, String> {
        self.0
            .source_document(quality::catalog::DATABASE, source)
            .await
            .map_err(|e| e.to_string())
    }

    async fn write(&self, source: &str, body: &str, author: &str) -> Result<String, String> {
        self.0
            .save_source_document(quality::catalog::DATABASE, source, body, author)
            .await
            .map_err(|e| e.to_string())
    }
}

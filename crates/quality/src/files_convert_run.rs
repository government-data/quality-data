//! The `convert` step's shell (decision 0114, point 6): for a cut of a
//! files dataset, the files [`crate::files_convert::choose`] picks, each
//! copied from the lake to the spool, checked against its part's layout,
//! converted to Parquet (rows and rejects) and written back once by
//! content and layout; then the cut's picks and the step's outcome. The
//! converter engine (the server's) claims the step and calls [`Converter::run`].
//!
//! Logged: dataset, cut, run, file name and counts; never a value.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use chrono::NaiveDate;
use quality_files::FileRef;
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::PgPool;

use crate::catalog::Catalog;
use crate::files::{conv_key, key_of, part_prefix, rejects_prefix};
use crate::files_api::LakeFiles;
use crate::files_convert::{self as fc, Converted, Failed, PartOf};
use crate::files_layouts::{self, PartLayout};
use crate::mapping::Mapping;

/// What the step needs.
#[derive(Clone)]
pub struct Converter {
    pub pool: PgPool,
    pub catalog: Arc<dyn Catalog>,
    pub lake: Arc<dyn LakeFiles>,
    /// Where files are copied while converted.
    pub spool: PathBuf,
}

/// A run's counts: files picked, records read, loaded, rejected.
pub type Counts = BTreeMap<String, u64>;

fn internal(what: &str, e: impl std::fmt::Display) -> Failed {
    tracing::warn!(what, "the converter: {e}");
    Failed::new("converter_unavailable", format!("{what}: not available"))
}

fn lake_failed(e: impl std::fmt::Display) -> Failed {
    tracing::warn!("the converter: the lake: {e}");
    Failed::new("lake_unavailable", "the lake did not answer")
}

impl std::fmt::Debug for Converter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Converter").finish_non_exhaustive()
    }
}

impl Converter {
    /// Runs the step `run` for `dataset`'s cut of `cut` and records how it
    /// ended (the outcome itself not recorded only if the database fails).
    pub async fn run(&self, run: &str, dataset: &str, cut: NaiveDate) -> Result<Counts, Failed> {
        let started = Instant::now();
        let source = self.source_of(dataset).await.unwrap_or_default();
        let outcome = self.convert(run, dataset, cut).await;
        let (counts, failed) = match &outcome {
            Ok(c) => (json!(c), None),
            Err(f) => (json!({}), Some(f)),
        };
        let at = (dataset, cut, run, source.as_str());
        if let Err(e) = fc::record_outcome(&self.pool, at, &counts, failed).await {
            tracing::warn!(run, dataset, %cut, "the converter: its outcome not recorded: {e}");
        }
        let seconds = started.elapsed().as_secs_f64();
        match &outcome {
            Ok(c) => {
                let rejected = c.get("rejected").copied().unwrap_or(0);
                crate::files_metrics::converted(&source, "done", seconds, rejected);
                tracing::info!(run, dataset, %cut, files = c.get("files"), read = c.get("read"),
                    loaded = c.get("loaded"), rejected, "a cut's files converted");
            }
            Err(f) => {
                crate::files_metrics::converted(&source, "failed", seconds, 0);
                tracing::warn!(run, dataset, %cut, error = f.class, cause = f.message,
                    "a cut's files not converted");
            }
        }
        outcome
    }

    async fn mapping(&self, dataset: &str) -> Result<Mapping, Failed> {
        let snapshot = self
            .catalog
            .snapshot(dataset)
            .await
            .map_err(|e| internal("catalog", e))?
            .ok_or_else(|| Failed::new("no_mapping", "the dataset has no mapping"))?;
        Mapping::parse(&snapshot.mapping)
            .map_err(|_| Failed::new("mapping_invalid", "the dataset's mapping does not parse"))
    }

    async fn source_of(&self, dataset: &str) -> Option<String> {
        let m = self.mapping(dataset).await.ok()?;
        Some(m.from?.value.source)
    }

    async fn convert(&self, run: &str, dataset: &str, cut: NaiveDate) -> Result<Counts, Failed> {
        let at = (dataset, cut, run);
        // An earlier run's picks go first: a run that fails before it picks
        // shows none, not the earlier run's.
        fc::record_picks(&self.pool, at, &[])
            .await
            .map_err(|e| internal("picks", e))?;
        let mapping = self.mapping(dataset).await?;
        let from = mapping
            .from
            .as_ref()
            .ok_or_else(|| Failed::new("mapping_has_no_source", "the mapping reads no source"))?;
        let (Some(series), part) = from.value.schema_and_table() else {
            return Err(Failed::new("source_table_has_no_schema", "no series named"));
        };
        let source = from.value.source.as_str();
        let layout = files_layouts::part(&self.pool, source, series, part)
            .await
            .map_err(|e| internal("layout", e))?
            .ok_or_else(|| {
                Failed::new("layout_not_saved", format!("{series}.{part} has no layout"))
            })?;
        let landed = fc::landings(&self.pool, source, &layout.folder)
            .await
            .map_err(|e| internal("files", e))?;
        let arrived = fc::arrived(layout.pattern.as_deref(), &landed);
        let loaded = fc::loaded(&self.pool, dataset, cut)
            .await
            .map_err(|e| internal("loads", e))?;
        let pick = fc::choose(&mapping, &arrived, &loaded, cut)?;
        for name in &pick.same_content {
            tracing::info!(run, dataset, %cut, file = name, "a file skipped: its content was read");
        }
        fc::record_picks(&self.pool, at, &pick.files)
            .await
            .map_err(|e| internal("picks", e))?;
        let p = PartOf {
            source,
            series,
            part,
            fingerprint: &layout.fingerprint,
        };
        let mut counts = Counts::new();
        for f in &pick.files {
            let converted = self.one(run, p, &layout, (&f.name, &f.sha256)).await?;
            for k in ["read", "loaded", "rejected", "blank"] {
                let n = converted.tally.get(k).and_then(serde_json::Value::as_u64);
                *counts.entry(k.into()).or_default() += n.unwrap_or(0);
            }
            fc::record_converted(&self.pool, at, &f.sha256, &converted)
                .await
                .map_err(|e| internal("picks", e))?;
        }
        counts.insert("files".into(), pick.files.len() as u64);
        Ok(counts)
    }

    /// One file under the part's layout: its conversion, made now unless
    /// made before.
    async fn one(
        &self,
        run: &str,
        p: PartOf<'_>,
        layout: &PartLayout,
        (name, sha256): (&str, &str),
    ) -> Result<Converted, Failed> {
        if let Some(c) = fc::conversion(&self.pool, p, sha256)
            .await
            .map_err(|e| internal("conversions", e))?
        {
            return Ok(c);
        }
        let not_there = || {
            Failed::new(
                "file_not_arrived",
                format!("file {name} is not in the lake"),
            )
        };
        let raw = key_of(&self.pool, p.source, &layout.folder, name, sha256)
            .await
            .map_err(|e| internal("files", e))?
            .ok_or_else(not_there)?;
        let stem = self.spool.join(format!("convert-{run}-{sha256}"));
        let paths = Spooled::new(&stem);
        let result = self
            .convert_file(p, layout, (name, sha256), &raw, &paths)
            .await;
        paths.remove().await;
        result
    }

    async fn convert_file(
        &self,
        p: PartOf<'_>,
        layout: &PartLayout,
        (name, sha256): (&str, &str),
        raw: &str,
        s: &Spooled,
    ) -> Result<Converted, Failed> {
        if !self.lake.get_file(raw, &s.raw).await.map_err(lake_failed)? {
            return Err(Failed::new(
                "file_not_arrived",
                format!("file {name} is not in the lake"),
            ));
        }
        let head = read_head(&s.raw).map_err(|e| internal("spool", e))?;
        let plan =
            quality_files::check(&layout.layout, &head).map_err(|m| fc::mismatch(name, &m))?;
        let file = FileRef {
            name: name.to_owned(),
            sha256: sha256.to_owned(),
            sheet: None,
        };
        let names = files_layouts::column_names(&layout.layout.names());
        let (l, paths) = (layout.layout.clone(), s.clone());
        let done =
            tokio::task::spawn_blocking(move || to_parquet(&paths, &l, &plan, &file, &names))
                .await
                .map_err(|e| internal("convert", e))??;
        let key = conv_key(
            &part_prefix(p.source, &layout.folder, p.series, p.part),
            sha256,
            p.fingerprint,
        );
        self.put(&key, &s.data).await?;
        let tally = &done.tally;
        let rejects_key = if tally.rejected > 0 {
            let k = conv_key(
                &rejects_prefix(p.source, &layout.folder, p.series, p.part),
                sha256,
                p.fingerprint,
            );
            self.put(&k, &s.rejects).await?;
            Some(k)
        } else {
            None
        };
        let converted = Converted {
            key,
            rejects_key,
            tally: json!({ "read": tally.read, "loaded": tally.loaded,
                           "rejected": tally.rejected, "blank": tally.blank,
                           "reasons": fc::reasons(&done.rejects) }),
        };
        fc::record_conversion(&self.pool, p, (sha256, name), &converted)
            .await
            .map_err(|e| internal("conversions", e))?;
        Ok(converted)
    }

    /// Writes a spooled Parquet to `key` (an object there already is the
    /// same conversion: write-once by content and layout).
    async fn put(&self, key: &str, path: &Path) -> Result<(), Failed> {
        let (size, sha) = hash_file(path).map_err(|e| internal("spool", e))?;
        self.lake
            .put_file(key, path, size, &sha)
            .await
            .map_err(lake_failed)?;
        Ok(())
    }
}

/// A file's spooled copies.
#[derive(Debug, Clone)]
struct Spooled {
    raw: PathBuf,
    data: PathBuf,
    rejects: PathBuf,
}

impl Spooled {
    fn new(stem: &Path) -> Self {
        let with = |ext: &str| {
            let mut p = stem.as_os_str().to_owned();
            p.push(ext);
            PathBuf::from(p)
        };
        Self {
            raw: with(".raw"),
            data: with(".parquet"),
            rejects: with(".rejects.parquet"),
        }
    }

    async fn remove(&self) {
        for p in [&self.raw, &self.data, &self.rejects] {
            let _ = tokio::fs::remove_file(p).await;
        }
    }
}

fn read_head(path: &Path) -> std::io::Result<Vec<u8>> {
    let mut head = Vec::new();
    std::fs::File::open(path)?
        .take(quality_files::SAMPLE_BYTES as u64)
        .read_to_end(&mut head)?;
    Ok(head)
}

fn hash_file(path: &Path) -> std::io::Result<(u64, String)> {
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let size = std::io::copy(&mut f, &mut h)?;
    let sha = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
    Ok((size, sha))
}

fn to_parquet(
    s: &Spooled,
    layout: &quality_files::Layout,
    plan: &quality_files::Plan,
    file: &FileRef,
    names: &[String],
) -> Result<quality_files_parquet::Converted, Failed> {
    use quality_files_parquet::ConvertError;
    let open = |p: &Path| std::fs::File::create(p).map(std::io::BufWriter::new);
    let src = std::fs::File::open(&s.raw).map_err(|e| internal("spool", e))?;
    let data = open(&s.data).map_err(|e| internal("spool", e))?;
    let rejects = open(&s.rejects).map_err(|e| internal("spool", e))?;
    let src = std::io::BufReader::new(src);
    quality_files_parquet::to_parquet(src, layout, plan, file, names, data, rejects).map_err(|e| {
        match e {
            ConvertError::Read(r) => Failed::new(
                quality_files::LayoutCode::FileUnreadable.code(),
                format!("file {}: not readable under its layout ({r:?})", file.name),
            ),
            ConvertError::Write(w) => internal("parquet", w),
        }
    })
}

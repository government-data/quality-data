//! The orchestrator's processes and tasks quality keeps (decision 0118): a
//! process (folder) «Calidad · <fuente>» per source, with a task (flow) per
//! dataset mapped from it and «listado de la fuente» for its listings and
//! records; «Calidad · plataforma» for what no source owns (gold's install,
//! maintenance, campaigns, deletions, the console). The module declares
//! the whole set ([`Topology::declaration`]); each chain and schedule names
//! its task ([`Topology::task_for_job`], [`Topology::task_for_schedule`])
//! and labels ([`labels`]).
//!
//! The topology in use is kept process-wide ([`set_current`]): none while
//! the orchestrator has not taken a declaration (an older one, without the
//! route), so chains and schedules then name no task and run on the old
//! flow.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};

use serde_json::{json, Map, Value};

use crate::schedule::Target;

/// The owner of quality's tasks in the orchestrator.
pub const OWNER: &str = "quality";

/// The platform's process.
pub const PLATFORM: &str = "platform";

/// The platform's tasks: key's suffix, name, description.
const PLATFORM_TASKS: &[(&str, &str, &str)] = &[
    (
        "install",
        "instalación de gold",
        "Instalar y actualizar las tablas de gold",
    ),
    ("maintain", "mantenimiento", "Mantener las tablas del lago"),
    (
        "campaigns",
        "avance de campañas",
        "Calcular el avance de las campañas",
    ),
    (
        "retract",
        "retiro de datos",
        "Retirar de gold los datos borrados",
    ),
    ("console", "consola", "Consultas de la consola"),
    ("other", "otros trabajos", "Trabajos sin fuente ni tabla"),
];

/// A dataset as the catalog maps it now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MappedDataset {
    pub dataset: String,
    /// The source its mapping reads, if any.
    pub source: Option<String>,
    /// The datasets its rules read (`references:`): it waits for their cut
    /// of the day.
    pub references: Vec<String>,
}

/// One task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Task {
    pub key: String,
    pub folder: String,
    pub name: String,
    pub description: String,
    pub waits_for: Vec<String>,
}

/// Every process and task quality keeps, and how jobs find theirs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Topology {
    /// Key and name.
    pub folders: Vec<(String, String)>,
    pub tasks: Vec<Task>,
    datasets: BTreeSet<String>,
    /// Each dataset's source, when it reads one the topology has.
    dataset_sources: BTreeMap<String, String>,
    sources: BTreeSet<String>,
    /// A source's other databases' catalog keys, to their source.
    catalogs: BTreeMap<String, String>,
}

/// Where a job runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Routed {
    Task(String),
    /// It names a dataset or source the topology does not have yet (just
    /// mapped or saved): declare again before handing it over.
    Unknown,
}

#[must_use]
pub fn dataset_key(dataset: &str) -> String {
    format!("dataset:{dataset}")
}

#[must_use]
pub fn listing_key(source: &str) -> String {
    format!("listing:{source}")
}

fn platform_key(task: &str) -> String {
    format!("platform:{task}")
}

fn source_folder(source: &str) -> String {
    format!("source:{source}")
}

/// The action whoever sees a process in the orchestrator must hold
/// (decision 0118, "Permissions"): a source's process, on that source; the
/// platform's, whose work touches every source's data (gold, maintenance,
/// deletions, the console), on every source.
pub const SEE_PROCESS: &str = "quality:ViewSources";

/// The resource [`SEE_PROCESS`] is asked on for the process `folder`.
fn process_resource(folder: &str) -> String {
    match folder.strip_prefix("source:") {
        Some(source) => format!("source/{source}"),
        None => "source/*".into(),
    }
}

/// What a process is called.
#[must_use]
pub fn process_name(source: Option<&str>) -> String {
    format!("Calidad · {}", source.unwrap_or("plataforma"))
}

impl Topology {
    /// The topology of `sources` (names), `datasets` and the catalog keys
    /// of the sources' other databases (key, source).
    #[must_use]
    pub fn new(
        sources: &[String],
        datasets: &[MappedDataset],
        catalogs: &[(String, String)],
    ) -> Self {
        let sources: BTreeSet<String> = sources.iter().cloned().collect();
        let mut folders = vec![(PLATFORM.to_string(), process_name(None))];
        let mut tasks: Vec<Task> = PLATFORM_TASKS
            .iter()
            .map(|(key, name, description)| Task {
                key: platform_key(key),
                folder: PLATFORM.into(),
                name: (*name).into(),
                description: (*description).into(),
                waits_for: Vec::new(),
            })
            .collect();
        for s in &sources {
            folders.push((source_folder(s), process_name(Some(s))));
            tasks.push(Task {
                key: listing_key(s),
                folder: source_folder(s),
                name: "listado de la fuente".into(),
                description: "Catálogo, listados y registros de la fuente".into(),
                waits_for: Vec::new(),
            });
        }
        let names: BTreeSet<String> = datasets.iter().map(|d| d.dataset.clone()).collect();
        let mut dataset_sources = BTreeMap::new();
        for d in datasets {
            if let Some(s) = d.source.as_deref().filter(|s| sources.contains(*s)) {
                dataset_sources.insert(d.dataset.clone(), s.to_string());
            }
            let folder = match d.source.as_deref().filter(|s| sources.contains(*s)) {
                Some(s) => source_folder(s),
                None => PLATFORM.into(),
            };
            let mut waits: Vec<String> = d
                .references
                .iter()
                .filter(|r| **r != d.dataset && names.contains(*r))
                .map(|r| dataset_key(r))
                .collect();
            waits.sort();
            waits.dedup();
            tasks.push(Task {
                key: dataset_key(&d.dataset),
                folder,
                name: d.dataset.clone(),
                description: "Cortes, pruebas de reglas y tableros de la tabla".into(),
                waits_for: waits,
            });
        }
        Self {
            folders,
            tasks,
            datasets: names,
            dataset_sources,
            catalogs: catalogs
                .iter()
                .filter(|(_, s)| sources.contains(s))
                .cloned()
                .collect(),
            sources,
        }
    }

    /// The body of `PUT …/internal/module-flows`.
    #[must_use]
    pub fn declaration(&self, engine: &str, line: &str, timeout_secs: u64) -> Value {
        json!({
            "owner": OWNER, "engine": engine, "line": line, "timeout_secs": timeout_secs,
            "folders": self.folders.iter()
                .map(|(key, name)| json!({ "key": key, "name": name, "permission": {
                    "action": SEE_PROCESS, "resource": process_resource(key) } }))
                .collect::<Vec<_>>(),
            "flows": self.tasks.iter()
                .map(|t| json!({ "key": t.key, "folder": t.folder, "name": t.name,
                                 "description": t.description, "waits_for": t.waits_for }))
                .collect::<Vec<_>>(),
        })
    }

    fn source_of_key(&self, key: &str) -> Option<&str> {
        if self.sources.contains(key) {
            return self.sources.get(key).map(String::as_str);
        }
        self.catalogs.get(key).map(String::as_str)
    }

    /// The task of a job of `kind` on `dataset`, with `parameters`.
    #[must_use]
    pub fn task_for_job(&self, kind: &str, dataset: Option<&str>, parameters: &Value) -> Routed {
        let platform = match kind {
            "install" => Some("install"),
            "maintain" => Some("maintain"),
            crate::campaigns::progress::JOB_KIND => Some("campaigns"),
            crate::dataset_delete::RETRACT => Some("retract"),
            "query" => Some("console"),
            _ => None,
        };
        if let Some(task) = platform {
            return Routed::Task(platform_key(task));
        }
        let source = parameters.get("source").and_then(Value::as_str);
        let listing = matches!(kind, "catalog" | crate::source_tables::KIND);
        if let (false, Some(d)) = (listing, dataset) {
            if self.datasets.contains(d) {
                return Routed::Task(dataset_key(d));
            }
        }
        if let Some(s) = source {
            return match self.source_of_key(s) {
                Some(s) => Routed::Task(listing_key(s)),
                None => Routed::Unknown,
            };
        }
        if dataset.is_some() {
            return Routed::Unknown;
        }
        Routed::Task(platform_key("other"))
    }

    /// The source `dataset` reads, when the topology has it.
    #[must_use]
    pub fn source_of_dataset(&self, dataset: &str) -> Option<&str> {
        self.dataset_sources.get(dataset).map(String::as_str)
    }

    /// The task a cut of `dataset` runs in.
    #[must_use]
    pub fn task_for_cut(&self, dataset: &str) -> Routed {
        if self.datasets.contains(dataset) {
            Routed::Task(dataset_key(dataset))
        } else {
            Routed::Unknown
        }
    }

    /// The task a schedule fires on; `None` while it is not declared.
    #[must_use]
    pub fn task_for_schedule(&self, target: &Target) -> Option<String> {
        let routed = match target {
            Target::Cut { dataset, .. } => self.task_for_cut(dataset),
            Target::Job {
                kind,
                dataset,
                parameters,
            } => self.task_for_job(kind, dataset.as_deref(), parameters),
        };
        match routed {
            Routed::Task(key) => Some(key),
            Routed::Unknown => None,
        }
    }
}

/// A chain's labels: its kind (`cut` for a cut's chain), dataset, cut and
/// source, as the job names them; a dataset's source, when the job names
/// none, from the topology in use (a schedule's fire names only the cut).
#[must_use]
pub fn labels(kind: &str, dataset: Option<&str>, parameters: &Value) -> Map<String, Value> {
    labels_in(current().as_deref(), kind, dataset, parameters)
}

pub(crate) fn labels_in(
    topology: Option<&Topology>,
    kind: &str,
    dataset: Option<&str>,
    parameters: &Value,
) -> Map<String, Value> {
    let mut out = Map::new();
    out.insert("kind".into(), json!(kind));
    if let Some(d) = dataset {
        out.insert("dataset".into(), json!(d));
    }
    for key in ["cut", "source"] {
        if let Some(v) = parameters.get(key).and_then(Value::as_str) {
            out.insert(key.into(), json!(v));
        }
    }
    if !out.contains_key("source") {
        let source = dataset.and_then(|d| topology?.source_of_dataset(d));
        if let Some(s) = source {
            out.insert("source".into(), json!(s));
        }
    }
    out.retain(|_, v| v.as_str().is_some_and(|t| (1..=200).contains(&t.len())));
    out
}

/// The `flow` of a chain or schedule naming `key`.
#[must_use]
pub fn flow_ref(key: &str) -> Value {
    json!({ "owner": OWNER, "key": key })
}

static CURRENT: RwLock<Option<Arc<Topology>>> = RwLock::new(None);
static REDECLARE: AtomicBool = AtomicBool::new(false);

/// The topology the orchestrator took last; `None` while it took none.
#[must_use]
pub fn current() -> Option<Arc<Topology>> {
    CURRENT.read().ok().and_then(|c| c.clone())
}

/// Keeps `topology` as the one the orchestrator took.
pub fn set_current(topology: Option<Topology>) {
    if let Ok(mut c) = CURRENT.write() {
        *c = topology.map(Arc::new);
    }
}

/// Asks for a declaration on the next round (a job named something the
/// topology does not have yet, or the orchestrator said `unknown_flow`).
pub fn ask_redeclare() {
    REDECLARE.store(true, Ordering::Relaxed);
}

/// Whether a declaration was asked for since the last call.
pub fn take_redeclare() -> bool {
    REDECLARE.swap(false, Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn topology() -> Topology {
        Topology::new(
            &["erp".into(), "files".into()],
            &[
                MappedDataset {
                    dataset: "advisors".into(),
                    source: Some("erp".into()),
                    references: vec![],
                },
                MappedDataset {
                    dataset: "clients".into(),
                    source: Some("erp".into()),
                    references: vec!["advisors".into(), "clients".into(), "gone".into()],
                },
                MappedDataset {
                    dataset: "derived".into(),
                    source: None,
                    references: vec![],
                },
            ],
            &[("erp__other".into(), "erp".into())],
        )
    }

    #[test]
    fn each_source_is_a_process_with_a_task_per_dataset_and_its_listing() {
        let t = topology();
        let names: Vec<&str> = t.folders.iter().map(|f| f.1.as_str()).collect();
        assert_eq!(
            names,
            ["Calidad · plataforma", "Calidad · erp", "Calidad · files"]
        );
        let clients = t.tasks.iter().find(|x| x.key == "dataset:clients").unwrap();
        assert_eq!(clients.folder, "source:erp");
        assert_eq!(
            clients.waits_for,
            ["dataset:advisors"],
            "itself and unknown left out"
        );
        let derived = t.tasks.iter().find(|x| x.key == "dataset:derived").unwrap();
        assert_eq!(derived.folder, PLATFORM);
        assert!(t.tasks.iter().any(|x| x.key == "listing:files"));
        let body = t.declaration("trino", "-", 3600);
        assert_eq!(body["owner"], "quality");
        let permissions: Vec<(&str, &str)> = body["folders"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| {
                (
                    f["key"].as_str().unwrap(),
                    f["permission"]["resource"].as_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            permissions,
            [
                ("platform", "source/*"),
                ("source:erp", "source/erp"),
                ("source:files", "source/files")
            ]
        );
        assert_eq!(body["folders"][1]["permission"]["action"], SEE_PROCESS);
        assert_eq!(body["flows"].as_array().unwrap().len(), t.tasks.len());
    }

    #[test]
    fn every_job_finds_its_task() {
        let t = topology();
        let task = |kind: &str, d: Option<&str>, p: Value| t.task_for_job(kind, d, &p);
        let k = |s: &str| Routed::Task(s.into());
        assert_eq!(task("install", None, json!({})), k("platform:install"));
        assert_eq!(
            task("retract", Some("old"), json!({})),
            k("platform:retract")
        );
        assert_eq!(task("query", None, json!({})), k("platform:console"));
        assert_eq!(
            task("tables", None, json!({"source": "erp"})),
            k("listing:erp")
        );
        assert_eq!(
            task("catalog", None, json!({"source": "erp__other"})),
            k("listing:erp")
        );
        assert_eq!(
            task("records", None, json!({"source": "files"})),
            k("listing:files")
        );
        assert_eq!(
            task("test_rule", Some("clients"), json!({})),
            k("dataset:clients")
        );
        assert_eq!(
            task("map", Some("new"), json!({"source": "erp"})),
            k("listing:erp")
        );
        assert_eq!(
            task("tables", None, json!({"source": "new"})),
            Routed::Unknown
        );
        assert_eq!(task("test_rule", Some("new"), json!({})), Routed::Unknown);
        assert_eq!(task("slas", None, json!({})), k("platform:other"));
        assert_eq!(t.task_for_cut("advisors"), k("dataset:advisors"));
        assert_eq!(t.task_for_cut("new"), Routed::Unknown);
    }

    #[test]
    fn labels_carry_what_the_job_names() {
        let l = labels_in(
            None,
            "cut",
            Some("clients"),
            &json!({"cut": "2026-12-25", "by": "x"}),
        );
        assert_eq!(
            Value::Object(l),
            json!({"kind": "cut", "dataset": "clients", "cut": "2026-12-25"})
        );
        let t = topology();
        let fired = labels_in(
            Some(&t),
            "cut",
            Some("clients"),
            &json!({"cut": "2026-12-25"}),
        );
        assert_eq!(fired["source"], "erp", "a fire names the dataset's source");
        let derived = labels_in(Some(&t), "cut", Some("derived"), &json!({}));
        assert!(!derived.contains_key("source"));
        let named = labels_in(Some(&t), "tables", None, &json!({"source": "erp__other"}));
        assert_eq!(named["source"], "erp__other", "what the job names wins");
    }
}

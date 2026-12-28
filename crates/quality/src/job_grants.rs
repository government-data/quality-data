//! The job users' neutral grants (decision 0090, point 7.2, ruling 17):
//! what each job user may do on the lake and the sources, in the shape
//! `engine-trino`'s rules merge takes (`{subject, namespace, tables,
//! privileges, rows}`), never in Trino's syntax. Pure: the caller gives
//! the datasets, their sources and the datasets their rules reference.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::layers::namespaces;

/// Gold's namespace in the warehouse.
pub const GOLD: &str = "quality_gold";
/// Gold's table of jobs' counts (ruling 53).
pub const JOB_COUNTS: &str = "job_counts";
/// The scratch namespace and its one table (point 8).
pub const SCRATCH: &str = "quality_scratch";
pub const SCRATCH_TABLE: &str = "record_icd";

/// The checked e-mail domains' namespace and table (decision 0097).
pub const REFERENCE: &str = "quality_ref";
pub const EMAIL_DOMAINS: &str = "email_domains";

/// A privilege a grant gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Privilege {
    Select,
    Insert,
    Delete,
}

use Privilege::{Delete, Insert, Select};

/// The rows of a table a grant gives: those whose `column` is in `in`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Rows {
    pub column: String,
    #[serde(rename = "in")]
    pub values: Vec<String>,
}

/// A column whose values a grant hides (the user's ruling of 2026-12-20:
/// personal data masked by the engine, whatever the statement): its name
/// as the table has it, and its type as the engine reported it, when known.
/// The engine's rules merge writes the mask (`engine-trino`: a text keeps
/// its last four characters, as [`crate::rule_test::mask`] shows a value;
/// any other or unknown type is hidden whole).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Masked {
    pub column: String,
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    pub ty: Option<String>,
}

/// One neutral grant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Grant {
    pub subject: String,
    /// A schema of the warehouse, or `<catalog>.<schema>` for a source.
    pub namespace: String,
    pub tables: Vec<String>,
    pub privileges: Vec<Privilege>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rows: Option<Rows>,
    /// The columns whose values it hides; none for most.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub masked: Vec<Masked>,
}

/// A dataset as its jobs see it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatasetJobs {
    pub dataset: String,
    /// The sources its extraction reads.
    pub sources: Vec<String>,
    /// The other datasets its approved rules reference.
    pub references: Vec<String>,
    /// Its bronze and silver table (the mapping's `source`), whose `$refs`
    /// its report user reads to pin the job (ruling 39).
    pub table: Option<String>,
    /// It is the owners' directory (decision 0098, ruling 8): its
    /// `directory` step's user reads its table for the core.
    pub directory: bool,
}

/// The users of the catalogs of databases no dataset's extraction reads
/// yet, opened in the explorer (decision 0108): `job_source_<key>` reads
/// `src_<key>` to list it. A key the merge would refuse gets none.
pub fn catalog_grants(keys: &[String]) -> Vec<Grant> {
    keys.iter()
        .filter(|k| is_name(k))
        .map(|k| {
            grant(
                &format!("job_source_{k}"),
                &format!("src_{k}.*"),
                &["*"],
                &[Select],
            )
        })
        .collect()
}

/// A name the rules merge takes: `[a-z0-9_]`, 1 to 63.
pub fn is_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 63
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn grant(subject: &str, namespace: &str, tables: &[&str], privileges: &[Privilege]) -> Grant {
    Grant {
        subject: subject.into(),
        namespace: namespace.into(),
        tables: tables.iter().map(|t| (*t).to_string()).collect(),
        privileges: privileges.to_vec(),
        rows: None,
        masked: Vec::new(),
    }
}

/// Gold's views with no `dataset` column: `SECURITY INVOKER` views over
/// gold's tables (`v_owner_group` reads `v_chart_owner_groups`), whose
/// rows the reader's own filters on those tables already give. A row filter
/// on `dataset` would fail every read of them ("Column 'dataset' cannot be
/// resolved"), so [`gold_by_dataset`] grants them unfiltered.
pub const GOLD_WITHOUT_DATASET: &[&str] = &["v_owner_group"];

/// `subject`'s `SELECT` on gold's `tables`, by `datasets`: one grant with
/// the row filter on `dataset` for the tables that have the column, and one
/// without a filter for those of [`GOLD_WITHOUT_DATASET`] among `tables`
/// (each table named once).
pub fn gold_by_dataset(subject: &str, tables: &[&str], datasets: Vec<String>) -> Vec<Grant> {
    let (plain, filtered): (Vec<&str>, Vec<&str>) = tables
        .iter()
        .partition(|t| GOLD_WITHOUT_DATASET.contains(t));
    let mut out = Vec::new();
    if !filtered.is_empty() {
        let mut g = grant(subject, GOLD, &filtered, &[Select]);
        g.rows = Some(Rows {
            column: "dataset".into(),
            values: datasets,
        });
        out.push(g);
    }
    if !plain.is_empty() {
        out.push(grant(subject, GOLD, &plain, &[Select]));
    }
    out
}

fn of_dataset(mut g: Grant, dataset: &str) -> Grant {
    g.rows = Some(Rows {
        column: "dataset".into(),
        values: vec![dataset.into()],
    });
    g
}

/// The grants of every job user: per dataset its `rules`, `report`,
/// `extract`, `sample` and `maint` users, `job_maint_gold`, and one
/// `job_source_<source>` per source. A dataset, source or reference whose
/// name the merge would refuse gets no grant.
pub fn job_grants(datasets: &[DatasetJobs]) -> Vec<Grant> {
    let mut out = Vec::new();
    let mut sources = BTreeSet::new();
    let tables: BTreeMap<&str, &str> = datasets
        .iter()
        .filter(|d| is_name(&d.dataset))
        .filter_map(|d| {
            Some((
                d.dataset.as_str(),
                d.table.as_deref().filter(|t| is_name(t))?,
            ))
        })
        .collect();
    for d in datasets.iter().filter(|d| is_name(&d.dataset)) {
        let srcs: Vec<&str> = d
            .sources
            .iter()
            .map(String::as_str)
            .filter(|s| is_name(s))
            .collect();
        sources.extend(srcs.iter().copied());
        dataset_grants(&mut out, d, &srcs, &tables);
    }
    out.push(grant("job_maint_gold", GOLD, &["*"], &[Select, Delete]));
    for s in sources {
        out.push(grant(
            &format!("job_source_{s}"),
            &format!("src_{s}.*"),
            &["*"],
            &[Select],
        ));
    }
    out
}

/// `user`'s `SELECT` on `dataset`'s bronze and silver `<table>$refs` only.
fn refs_grants(out: &mut Vec<Grant>, user: &str, dataset: &str, table: &str) {
    let refs = format!("{table}$refs");
    for ns in &namespaces(dataset) {
        out.push(grant(user, ns, &[refs.as_str()], &[Select]));
    }
}

fn dataset_grants(
    out: &mut Vec<Grant>,
    d: &DatasetJobs,
    sources: &[&str],
    tables: &BTreeMap<&str, &str>,
) {
    let name = d.dataset.as_str();
    let layers = namespaces(name);
    let rules = format!("job_rules_{name}");
    let mut read: BTreeSet<String> = layers.iter().cloned().collect();
    for r in d.references.iter().filter(|r| is_name(r) && *r != name) {
        read.extend(namespaces(r));
    }
    for ns in &read {
        out.push(grant(&rules, ns, &["*"], &[Select]));
    }
    // Trino refuses a filtered INSERT or DELETE without SELECT (T4).
    let writes = [Select, Insert, Delete];
    out.push(of_dataset(grant(&rules, GOLD, &["*"], &writes), name));
    out.push(of_dataset(
        grant(&rules, SCRATCH, &[SCRATCH_TABLE], &writes),
        name,
    ));
    // The scratch insert hashes the keys in-engine with the findings key
    // (point 8.6): `SELECT` for `job_rules_*` only.
    out.push(grant(&rules, SECRETS, &[FINDINGS_KEY], &[Select]));
    let report = format!("job_report_{name}");
    out.push(of_dataset(grant(&report, GOLD, &["*"], &[Select]), name));
    // Snapshot ids only: one exact `<table>$refs` per layer, no wildcard
    // (ruling 39; the spelling settled with `trino-rules` 2026-11-25).
    if let Some(t) = d.table.as_deref().filter(|t| is_name(t)) {
        refs_grants(out, &report, name, t);
    }
    // And its references' (ruling 61): the evaluate pins them too.
    for r in d.references.iter().filter(|r| is_name(r) && *r != name) {
        if let Some(t) = tables.get(r.as_str()) {
            refs_grants(out, &report, r, t);
        }
    }
    let extract = format!("job_extract_{name}");
    for s in sources {
        out.push(grant(&extract, &format!("src_{s}.*"), &["*"], &[Select]));
    }
    let sample = format!("job_sample_{name}");
    let maint = format!("job_maint_{name}");
    // A retry deletes its own run's earlier load from bronze, after a
    // count of it through gold's `job_counts` (ruling 67); the bundle's
    // statement names the load. A derive, run as this user too, removes
    // silver's rows of the cut's load the same way before it inserts them.
    let [bronze, silver] = &layers;
    out.push(grant(&extract, bronze, &["*"], &[Select, Insert, Delete]));
    out.push(grant(&extract, silver, &["*"], &[Select, Insert, Delete]));
    out.push(of_dataset(
        grant(&extract, GOLD, &[JOB_COUNTS], &writes),
        name,
    ));
    for ns in &layers {
        out.push(grant(&sample, ns, &["*"], &[Select]));
        out.push(grant(&maint, ns, &["*"], &writes));
    }
    // A tested rule reads its references' silver, pinned (ruling 105).
    for r in d.references.iter().filter(|r| is_name(r) && *r != name) {
        let [_, silver] = namespaces(r);
        out.push(grant(&sample, &silver, &["*"], &[Select]));
    }
    out.push(of_dataset(
        grant(&maint, SCRATCH, &[SCRATCH_TABLE], &writes),
        name,
    ));
    domains_grants(out, name, &layers);
    // The owners' directory step's own user (decision 0098, ruling 8):
    // its table in both layers (silver, or the bronze typed in its place).
    if let Some(t) = d.table.as_deref().filter(|t| d.directory && is_name(t)) {
        let directory = format!("job_directory_{name}");
        for ns in &layers {
            out.push(grant(&directory, ns, &[t], &[Select]));
        }
    }
}

/// A `domains` job's user, `job_domains_<d>` (decision 0097): reads its
/// dataset's layers and writes the checked e-mail domains, which every
/// installation's datasets share (a domain checked once serves all); its
/// rule and sample users read them (`domain_resolves`). Its report user
/// already reads the layers' `$refs` to pin the cut.
fn domains_grants(out: &mut Vec<Grant>, name: &str, layers: &[String; 2]) {
    let domains = format!("job_domains_{name}");
    for ns in layers {
        out.push(grant(&domains, ns, &["*"], &[Select]));
    }
    out.push(grant(
        &domains,
        REFERENCE,
        &[EMAIL_DOMAINS],
        &[Select, Insert, Delete],
    ));
    for user in ["rules", "sample"] {
        out.push(grant(
            &format!("job_{user}_{name}"),
            REFERENCE,
            &[EMAIL_DOMAINS],
            &[Select],
        ));
    }
}

/// A console statement's run as its grants see it (decision 0090, ruling
/// 84): its user's target (`r` and the run's hex), the datasets its asker
/// may view and, of those, the ones whose personal data the asker may see
/// (`quality:ViewPersonalData`, the ruling of 2026-12-20).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsoleRun {
    pub target: String,
    pub datasets: Vec<String>,
    pub personal: Vec<String>,
}

/// A dataset's bronze and silver columns as far as quality knows them: what
/// its latest extract and derive read back, and what its mapping writes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LayerColumns {
    pub bronze: Vec<Masked>,
    pub silver: Vec<Masked>,
}

impl LayerColumns {
    /// A dataset's columns from its `mapping` and what its latest extract
    /// (`bronze`) and derive (`silver`) read back, `[name, type]` each. A
    /// column read back keeps the type the engine reported; one only the
    /// mapping names is added, bronze's with no type (the source's, cast at
    /// the extract), silver's with the type its field's kind makes, so a
    /// column a `prepare` adds before the next derive is named already.
    /// Silver's only when the dataset has silver.
    pub fn of(
        mapping: &crate::mapping::Mapping,
        bronze: &[(String, String)],
        silver: &[(String, String)],
    ) -> Self {
        use crate::mapping::Kind;
        let read = |cols: &[(String, String)]| -> Vec<Masked> {
            cols.iter()
                .map(|(n, t)| Masked {
                    column: n.clone(),
                    ty: Some(t.clone()),
                })
                .collect()
        };
        let mut out = Self {
            bronze: read(bronze),
            silver: read(silver),
        };
        for f in mapping.fields.values() {
            out.bronze.push(Masked {
                column: f.value.column.clone(),
                ty: None,
            });
        }
        if crate::layers::silver(mapping).is_some() {
            for (name, f) in &mapping.fields {
                let ty = match f.value.kind {
                    Kind::Text => "varchar",
                    Kind::Number => "double",
                    Kind::Date => "date",
                    Kind::Boolean => "boolean",
                };
                out.silver.push(Masked {
                    column: name.clone(),
                    ty: Some(ty.into()),
                });
            }
            out.silver.push(Masked {
                column: crate::layers::ENTITY_KEY.into(),
                ty: Some("varchar".into()),
            });
        }
        out
    }
}

/// The columns the platform writes, with no value of the source: the cut,
/// the load, the derivation's digest, whether the key normalized, a change
/// deleted, a file's provenance. Every other column of bronze and silver is the source's
/// (decision 0064), `_entity_key` (the normalized key) included.
pub const PLATFORM_COLUMNS: &[&str] = &[
    "cut",
    "_load",
    crate::layers::DERIVED_BY,
    crate::layers::KEY_NORMALIZED,
    "_deleted",
    // A file's provenance and its rejects' column and reason (decision
    // 0114, points 5 and 8): never masked.
    "_file",
    "_sheet",
    "_line",
    "_offset",
    "_column",
    "_reason",
];

/// `columns` but the platform's, each named once (case ignored; the first
/// kept).
fn source_values(columns: &[Masked]) -> Vec<Masked> {
    let mut seen = BTreeSet::new();
    columns
        .iter()
        .filter(|c| !PLATFORM_COLUMNS.contains(&c.column.to_lowercase().as_str()))
        .filter(|c| seen.insert(c.column.to_lowercase()))
        .cloned()
        .collect()
}

/// Each open console run's user, `job_console_<target>`: `SELECT` on the
/// bronze and silver of its datasets, and on `gold_tables` for those
/// datasets' rows only; never a source, never another dataset. Of a dataset
/// whose personal data the asker may not see, every column of the source in
/// bronze and silver is masked (`columns` names them); a layer whose
/// columns are not known is not granted at all.
pub fn console_grants(
    runs: &[ConsoleRun],
    gold_tables: &[&str],
    columns: &BTreeMap<String, LayerColumns>,
) -> Vec<Grant> {
    let mut out = Vec::new();
    for run in runs.iter().filter(|r| is_name(&r.target)) {
        let user = format!("job_console_{}", run.target);
        let datasets: Vec<String> = run
            .datasets
            .iter()
            .filter(|d| is_name(d))
            .cloned()
            .collect();
        if datasets.is_empty() {
            continue;
        }
        for d in &datasets {
            let [bronze, silver] = namespaces(d);
            if run.personal.contains(d) {
                out.push(grant(&user, &bronze, &["*"], &[Select]));
                out.push(grant(&user, &silver, &["*"], &[Select]));
                continue;
            }
            let Some(known) = columns.get(d) else {
                continue;
            };
            for (ns, cols) in [(bronze, &known.bronze), (silver, &known.silver)] {
                let masked = source_values(cols);
                if masked.is_empty() {
                    continue;
                }
                let mut g = grant(&user, &ns, &["*"], &[Select]);
                g.masked = masked;
                out.push(g);
            }
        }
        out.extend(gold_by_dataset(&user, gold_tables, datasets));
    }
    out
}

/// The findings key's namespace and table (decision 0090, point 8.6).
pub const SECRETS: &str = "quality_secrets";
pub const FINDINGS_KEY: &str = "findings_key";

/// Each open entity lookup's user, `job_lookup_<target>` (ruling 102):
/// `SELECT` on the findings key, and on gold's `entity_icd`, `run_summary`
/// and `current_run` for its datasets' rows only.
pub fn lookup_grants(runs: &[ConsoleRun]) -> Vec<Grant> {
    let mut out = Vec::new();
    for run in runs.iter().filter(|r| is_name(&r.target)) {
        let user = format!("job_lookup_{}", run.target);
        let datasets: Vec<String> = run
            .datasets
            .iter()
            .filter(|d| is_name(d))
            .cloned()
            .collect();
        if datasets.is_empty() {
            continue;
        }
        out.push(grant(&user, SECRETS, &[FINDINGS_KEY], &[Select]));
        let mut gold = grant(
            &user,
            GOLD,
            &["entity_icd", "run_summary", "current_run"],
            &[Select],
        );
        gold.rows = Some(Rows {
            column: "dataset".into(),
            values: datasets,
        });
        out.push(gold);
    }
    out
}

#[cfg(test)]
#[path = "job_grants_masks_tests.rs"]
mod masks_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_console_run_reads_only_its_askers_datasets() {
        let runs = [
            ConsoleRun {
                target: "r0b9c6a1e000040008000000000000091".into(),
                datasets: vec!["loans".into(), "Bad-Name".into()],
                personal: vec!["loans".into()],
            },
            ConsoleRun {
                target: "rnone".into(),
                datasets: vec![],
                personal: vec![],
            },
        ];
        let g = console_grants(&runs, &["run_summary"], &BTreeMap::new());
        let user = "job_console_r0b9c6a1e000040008000000000000091";
        assert!(g.iter().all(|g| g.subject == user));
        let namespaces: Vec<&str> = g.iter().map(|g| g.namespace.as_str()).collect();
        assert_eq!(namespaces, ["loans_bronze", "loans_silver", GOLD]);
        assert_eq!(
            g[2].rows,
            Some(Rows {
                column: "dataset".into(),
                values: vec!["loans".into()]
            })
        );
        assert_eq!(g[2].tables, ["run_summary"]);
    }

    #[test]
    fn a_gold_view_without_dataset_is_granted_without_its_filter() {
        let runs = [ConsoleRun {
            target: "r1".into(),
            datasets: vec!["loans".into()],
            personal: vec!["loans".into()],
        }];
        let g = console_grants(
            &runs,
            &["run_summary", "v_owner_group", "v_findings"],
            &BTreeMap::new(),
        );
        let gold: Vec<&Grant> = g.iter().filter(|g| g.namespace == GOLD).collect();
        assert_eq!(gold.len(), 2);
        assert_eq!(gold[0].tables, ["run_summary", "v_findings"]);
        assert_eq!(
            gold[0].rows,
            Some(Rows {
                column: "dataset".into(),
                values: vec!["loans".into()]
            })
        );
        assert_eq!(gold[1].tables, ["v_owner_group"]);
        assert_eq!(gold[1].rows, None);
        // Only those tables asked: no view without dataset, one grant.
        let only = gold_by_dataset("s", &["v_findings"], vec!["loans".into()]);
        assert_eq!(only.len(), 1);
        assert!(only[0].rows.is_some());
    }

    #[test]
    fn the_sample_user_reads_its_references_silver_only() {
        let g = job_grants(&[DatasetJobs {
            dataset: "clients".into(),
            sources: vec![],
            references: vec!["owners".into()],
            table: None,
            directory: false,
        }]);
        let sample: Vec<&str> = g
            .iter()
            .filter(|g| g.subject == "job_sample_clients")
            .map(|g| g.namespace.as_str())
            .collect();
        // And the checked e-mail domains, which a tested rule may read.
        assert_eq!(
            sample,
            [
                "clients_bronze",
                "clients_silver",
                "owners_silver",
                "quality_ref"
            ]
        );
    }

    #[test]
    fn a_lookup_reads_the_key_and_its_datasets_entities_only() {
        let g = lookup_grants(&[ConsoleRun {
            target: "r0b9c6a1e000040008000000000000101".into(),
            datasets: vec!["loans".into()],
            personal: vec![],
        }]);
        let places: Vec<(&str, Vec<String>)> = g
            .iter()
            .map(|g| (g.namespace.as_str(), g.tables.clone()))
            .collect();
        assert_eq!(
            places[0],
            ("quality_secrets", vec!["findings_key".to_string()])
        );
        assert_eq!(places[1].0, GOLD);
        assert!(g[0].rows.is_none() && g[1].rows.is_some());
        assert!(g
            .iter()
            .all(|g| g.subject == "job_lookup_r0b9c6a1e000040008000000000000101"));
    }
}

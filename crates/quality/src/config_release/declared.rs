//! The sources a configuration release declares (quality-sdk decision
//! 0025, point 4): `catalog/sources/<source>.yaml`, a driver and the
//! fields that are not secret. Never a secret: a source's user and
//! password are written by an administrator on the installation, who
//! finds the declaration prefilled. A declaration never changes a source
//! that exists. Pure: the store keeps them.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::source::{Source, SourceError};

/// A source's file of the release.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, serde::Serialize)]
pub struct SourceIn {
    pub name: String,
    pub yaml: String,
}

/// A source as the release declares it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Declared {
    pub name: String,
    pub driver: String,
    pub fields: BTreeMap<String, String>,
    /// Its loads' watch (decision 0115), as the catalog keeps it: the
    /// `monitoring:` section written again in one order.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub monitoring: Option<String>,
    /// The tables its quality dashboard shows (decision 0116, checked per
    /// table), when the file says: none is no dashboard.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dashboard: Option<BTreeSet<String>>,
}

impl Declared {
    /// The source's document the catalog keeps (its `monitoring:` and its
    /// `dashboard:` line), `None` when the file says neither.
    pub fn document(&self) -> Option<String> {
        if self.monitoring.is_none() && self.dashboard.is_none() {
            return None;
        }
        let doc = self.monitoring.clone().unwrap_or_default();
        Some(crate::source_dashboard::with_chosen(
            &doc,
            &self.dashboard.clone().unwrap_or_default(),
        ))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    driver: String,
    #[serde(default)]
    fields: BTreeMap<String, Scalar>,
    /// A files source's location (decision 0114, amendment of
    /// 2026-12-22): `{bucket, prefix}`, a data bucket of the lake, or with
    /// `endpoint` (and `region`, `ca`) a bucket of an S3-compatible store
    /// whose access key the administrator writes on the installation.
    #[serde(default)]
    location: Option<LocationIn>,
    /// Its loads' watch (decision 0115).
    #[serde(default)]
    monitoring: Option<serde_json::Value>,
    /// Its quality dashboard (decision 0116): the tables it shows,
    /// `[dataset, …]`; `false` or `[]` is none.
    #[serde(default)]
    dashboard: Option<DashboardIn>,
}

/// The `dashboard:` line as a release writes it.
#[derive(Deserialize)]
#[serde(untagged)]
enum DashboardIn {
    Tables(Vec<String>),
    Flag(bool),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LocationIn {
    bucket: String,
    #[serde(default)]
    prefix: Option<String>,
    #[serde(default)]
    endpoint: Option<String>,
    #[serde(default)]
    region: Option<String>,
    #[serde(default)]
    ca: Option<String>,
}

impl LocationIn {
    /// The source's fields it says.
    fn fields(self) -> Vec<(String, String)> {
        let kind = if self.endpoint.is_some() {
            "s3"
        } else {
            "lake"
        };
        let mut out = vec![
            ("location".to_string(), kind.to_string()),
            ("bucket".to_string(), self.bucket),
        ];
        for (k, v) in [
            ("prefix", self.prefix),
            ("endpoint", self.endpoint),
            ("region", self.region),
            ("ca", self.ca),
        ] {
            if let Some(v) = v.filter(|v| !v.is_empty()) {
                out.push((k.to_string(), v));
            }
        }
        out
    }
}

/// A field's value as YAML writes it: `1433` and `true` as well as text.
#[derive(Deserialize)]
#[serde(untagged)]
enum Scalar {
    Flag(bool),
    Number(u64),
    Text(String),
}

impl Scalar {
    fn text(self) -> String {
        match self {
            Scalar::Flag(b) => b.to_string(),
            Scalar::Number(n) => n.to_string(),
            Scalar::Text(t) => t,
        }
    }
}

/// The declaration in `s`, or why it is refused: `catalog/sources/<name>.yaml:
/// <reason>`, by field key only. Fields may be left out (the administrator
/// writes them); a secret one, an unknown one or a bad value refuses it.
pub fn declare(s: &SourceIn) -> Result<Declared, String> {
    let at = |why: String| format!("catalog/sources/{}.yaml: {why}", s.name);
    let file: File = serde_saphyr::from_str(&s.yaml)
        .map_err(|_| at("not a source's declaration (driver, fields)".into()))?;
    let mut fields: BTreeMap<String, String> = file
        .fields
        .into_iter()
        .map(|(k, v)| (k, v.text()))
        .collect();
    if let Some(location) = file.location {
        if file.driver != crate::source::FILES.id {
            return Err(at("location: only a files source's".into()));
        }
        fields.extend(location.fields());
    }
    let monitoring = match &file.monitoring {
        Some(m) => {
            let doc = serde_json::json!({ "monitoring": m }).to_string();
            let settings = quality_load_watch::parse(Some(&doc)).map_err(at)?;
            Some(quality_load_watch::write(&settings))
        }
        None => None,
    };
    let source = Source {
        name: s.name.clone(),
        driver: file.driver,
        fields,
        secrets: BTreeMap::new(),
    };
    if let Err(errors) = source.validate() {
        let wrong: Vec<String> = errors
            .iter()
            .filter_map(|e| match e {
                SourceError::Missing(_) => None,
                SourceError::Name => Some("not a source's name".into()),
                SourceError::UnknownDriver => Some(format!("driver {:?}: unknown", source.driver)),
                SourceError::UnknownField(k) => Some(format!("{k}: not a field of its driver")),
                SourceError::WrongPlace(k) => {
                    Some(format!("{k}: a secret, never written in a release"))
                }
                SourceError::Port(k) | SourceError::Value(k) => Some(format!("{k}: not a value")),
            })
            .collect();
        if !wrong.is_empty() {
            return Err(at(wrong.join("; ")));
        }
    }
    let dashboard = match file.dashboard {
        None => None,
        Some(DashboardIn::Flag(false)) => Some(BTreeSet::new()),
        Some(DashboardIn::Flag(true)) => {
            return Err(at(
                "dashboard: name the tables it shows, `dashboard: [dataset, …]`".into(),
            ))
        }
        Some(DashboardIn::Tables(names)) => {
            if let Some(bad) = names.iter().find(|n| !crate::job_grants::is_name(n)) {
                return Err(at(format!("dashboard: {bad:?} is not a dataset's name")));
            }
            Some(names.into_iter().collect())
        }
    };
    Ok(Declared {
        name: source.name,
        driver: source.driver,
        fields: source.fields,
        monitoring,
        dashboard,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn declared(yaml: &str) -> Result<Declared, String> {
        declare(&SourceIn {
            name: "entregas".into(),
            yaml: yaml.into(),
        })
    }

    #[test]
    fn a_files_source_declares_its_location_never_its_keys() {
        let lake = declared("driver: files\nlocation: {bucket: files, prefix: ventas/}\n").unwrap();
        assert_eq!(lake.fields["location"], "lake");
        assert_eq!(lake.fields["bucket"], "files");
        assert_eq!(lake.fields["prefix"], "ventas/");
        // An S3-compatible store: its keys are written on the installation.
        let s3 = declared(
            "driver: files\nlocation: {endpoint: 'https://s3.example', bucket: entregas}\n",
        )
        .unwrap();
        assert_eq!(s3.fields["location"], "s3");
        assert!(declared("driver: files\nlocation: {bucket: qd-lake}\n").is_err());
        assert!(declared("driver: postgres\nlocation: {bucket: files}\n").is_err());
        assert!(declared("driver: files\nlocation: {bucket: files, secret_key: x}\n").is_err());
    }

    #[test]
    fn a_source_declares_its_loads_watch_checked() {
        let d = declared(
            "driver: files\nmonitoring:\n  sensitivity: 4\n  tables:\n    ventas: {zero_is_normal: true}\n",
        )
        .unwrap();
        let m = d.monitoring.unwrap();
        let back = quality_load_watch::parse(Some(&m)).unwrap();
        assert!((back.rules.sensitivity - 4.0).abs() < 1e-12);
        assert!(
            back.rules_of("ventas", quality_load_watch::Series::Rows)
                .zero_is_normal
                == Some(true)
        );
        let e = declared("driver: files\nmonitoring:\n  sensitivity: 0\n").unwrap_err();
        assert!(
            e.contains("catalog/sources/entregas.yaml") && e.contains("sensitivity"),
            "{e}"
        );
        assert!(declared("driver: files\n").unwrap().monitoring.is_none());
        assert!(declared("driver: files\n").unwrap().document().is_none());
    }

    #[test]
    fn a_source_declares_its_dashboard() {
        let d = declared("driver: files\ndashboard: [ventas, compras]\n").unwrap();
        assert_eq!(
            d.dashboard,
            Some(["compras".to_string(), "ventas".to_string()].into())
        );
        assert_eq!(
            d.document().as_deref(),
            Some("dashboard: [\"compras\", \"ventas\"]\n")
        );
        let d = declared("driver: files\ndashboard:\n  - ventas\nmonitoring:\n  sensitivity: 4\n")
            .unwrap();
        let doc = d.document().unwrap();
        assert!(doc.starts_with("monitoring:\n") && doc.ends_with("dashboard: [\"ventas\"]\n"));
        assert!(crate::source_dashboard::shown(Some(&doc)));
        let off = declared("driver: files\ndashboard: false\n").unwrap();
        assert_eq!(off.document().as_deref(), Some(""));
        let e = declared("driver: files\ndashboard: true\n").unwrap_err();
        assert!(e.contains("name the tables"), "{e}");
        assert!(declared("driver: files\ndashboard: [Mal-Nombre]\n").is_err());
        assert!(declared("driver: files\ndashboard: si\n").is_err());
    }
}

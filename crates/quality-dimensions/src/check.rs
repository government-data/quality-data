//! A catalog file checked into a [`Catalog`]: every entry's keys hold
//! together, the checks are ones the form proposes, every text an entry
//! names exists in every language. All findings at once, each with its
//! place (`validity.amount.check`).

use quality_columns::ColumnClass;
use quality_rules_model::{Dimension, Pattern};

use crate::catalog::{
    Catalog, CheckSpec, FormatSpec, Localized, MeasureSpec, Proposed, ValidationSpec,
};
use crate::file::{CatalogFile, EntryFile};
use crate::vocab::{Condition, Target, DIMENSIONS};

/// Something wrong in a catalog: where and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// `<dimension>.<target>[.<key>]` or `texts.<name>`.
    pub path: String,
    pub message: String,
}

impl std::fmt::Display for Finding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.path, self.message)
    }
}

/// The patterns the form proposes; the others stay hand rules.
pub const PROPOSED_CHECKS: [Pattern; 4] = [
    Pattern::Required,
    Pattern::Format,
    Pattern::Range,
    Pattern::Unique,
];

/// `file` checked: the catalog, or every finding.
pub fn check(file: &CatalogFile) -> Result<Catalog, Vec<Finding>> {
    let mut findings = Vec::new();
    let mut texts = std::collections::BTreeMap::new();
    for (name, text) in &file.texts {
        let Some(text) = text else { continue };
        if text.es.trim().is_empty() || text.en.trim().is_empty() {
            findings.push(finding(format!("texts.{name}"), "needs both es and en"));
        }
        texts.insert(
            name.clone(),
            Localized {
                es: text.es.clone(),
                en: text.en.clone(),
            },
        );
    }
    let mut entries = Vec::new();
    for (dimension, section) in DIMENSIONS.into_iter().zip(file.sections()) {
        for (target, entry) in section {
            let Some(entry) = entry else { continue };
            let mut at = Place {
                path: format!("{}.{}", dimension.name(), target.name()),
                findings: &mut findings,
            };
            if let Some(p) = entry_of(dimension, *target, entry, &texts, &mut at) {
                entries.push(p);
            }
        }
    }
    let alerts = alerts_of(file, &texts, &mut findings);
    if findings.is_empty() {
        Ok(Catalog {
            entries,
            texts,
            alerts,
        })
    } else {
        Err(findings)
    }
}

/// The alerts by check: each a check's name and a text that exists.
fn alerts_of(
    file: &CatalogFile,
    texts: &std::collections::BTreeMap<String, Localized>,
    findings: &mut Vec<Finding>,
) -> std::collections::BTreeMap<String, String> {
    use serde::de::IntoDeserializer;
    use serde::Deserialize;
    let mut out = std::collections::BTreeMap::new();
    for (check, name) in &file.alerts {
        let Some(name) = name else { continue };
        let path = format!("alerts.{check}");
        let known: Result<Pattern, serde::de::value::Error> =
            Pattern::deserialize(check.as_str().into_deserializer());
        if known.is_err() {
            findings.push(finding(path, "not a check"));
        } else if !texts.contains_key(name) {
            findings.push(finding(path, &format!("no text `{name}` under texts")));
        } else {
            out.insert(check.clone(), name.clone());
        }
    }
    out
}

fn finding(path: String, message: &str) -> Finding {
    Finding {
        path,
        message: message.to_string(),
    }
}

/// Where an entry is, collecting its findings.
struct Place<'a> {
    path: String,
    findings: &'a mut Vec<Finding>,
}

impl Place<'_> {
    fn refuse(&mut self, key: &str, message: &str) {
        let path = if key.is_empty() {
            self.path.clone()
        } else {
            format!("{}.{key}", self.path)
        };
        self.findings.push(finding(path, message));
    }
}

fn entry_of(
    dimension: Dimension,
    target: Target,
    e: &EntryFile,
    texts: &std::collections::BTreeMap<String, Localized>,
    at: &mut Place<'_>,
) -> Option<Proposed> {
    let before = at.findings.len();
    if dimension == Dimension::Consistency {
        at.refuse(
            "",
            "consistency is never proposed: a sum that must match stays a hand rule",
        );
    }
    let measure = measure_of(dimension, e, at);
    let validation = validation_of(dimension, target, e, texts, at);
    let timeliness_date =
        dimension == Dimension::Timeliness && target == Target::Class(ColumnClass::Updated);
    if e.default_days.is_some() && !timeliness_date {
        at.refuse("default_days", "only timeliness.updated takes default_days");
    }
    if measure.is_none() && validation.is_none() && at.findings.len() == before {
        at.refuse(
            "",
            "proposes nothing: no measure and no check (remove it with ~)",
        );
    }
    (at.findings.len() == before).then_some(Proposed {
        dimension,
        target,
        measure,
        validation,
        default_days: e.default_days.filter(|_| timeliness_date),
    })
}

fn measure_of(dimension: Dimension, e: &EntryFile, at: &mut Place<'_>) -> Option<MeasureSpec> {
    let validity = dimension == Dimension::Validity;
    if e.kind.is_some() && !validity {
        at.refuse("kind", "only a validity entry has a kind");
    }
    if !e.measure {
        if e.kind.is_some() {
            at.refuse("kind", "a kind needs the measure (measure: false)");
        }
        return None;
    }
    if !validity {
        return Some(MeasureSpec::Listed);
    }
    let Some(kind) = e.kind else {
        at.refuse(
            "kind",
            "a validity measure needs its kind: document, name, phone, email, date, financial",
        );
        return None;
    };
    let dated = kind == quality_rules_model::ValidityKind::Date;
    if !dated && e.check != Some(Pattern::Range) && (e.min.is_some() || e.max.is_some()) {
        at.refuse("min", "bounds go with a date's validity or a range check");
    }
    if dated && e.min.is_none() {
        at.refuse("min", "a date's validity needs its first valid date (min)");
    }
    let bound =
        |b: &Option<quality_rules_model::Text>| b.as_ref().filter(|_| dated).map(|t| t.0.clone());
    Some(MeasureSpec::Validity {
        kind,
        min: bound(&e.min),
        max: bound(&e.max),
    })
}

fn validation_of(
    dimension: Dimension,
    target: Target,
    e: &EntryFile,
    texts: &std::collections::BTreeMap<String, Localized>,
    at: &mut Place<'_>,
) -> Option<ValidationSpec> {
    let Some(pattern) = e.check else {
        for (key, set) in [
            ("severity", e.severity.is_some()),
            ("pattern", e.pattern.is_some()),
            ("named", e.named.is_some()),
            ("unless", e.unless.is_some()),
            ("alert", e.alert.is_some()),
            ("label", e.label.is_some()),
        ] {
            if set {
                at.refuse(key, "goes with a check");
            }
        }
        return None;
    };
    if matches!(dimension, Dimension::Accuracy | Dimension::Timeliness) {
        at.refuse("check", "accuracy and timeliness propose a measure only");
    }
    if e.unless == Some(Condition::Negatives) && target != Target::Class(ColumnClass::Amount) {
        at.refuse("unless", "negatives is an amount's option");
    }
    let check = check_of(pattern, e, at)?;
    let Some(severity) = e.severity else {
        at.refuse(
            "severity",
            "a check needs its severity: blocking, major, minor",
        );
        return None;
    };
    let alert = text_name(e.alert.as_ref(), "alert", texts, at)?;
    let label = text_name(e.label.as_ref(), "label", texts, at)?;
    Some(ValidationSpec {
        check,
        severity,
        unless: e.unless,
        alert,
        label,
    })
}

fn check_of(pattern: Pattern, e: &EntryFile, at: &mut Place<'_>) -> Option<CheckSpec> {
    if !PROPOSED_CHECKS.contains(&pattern) {
        at.refuse(
            "check",
            "the form proposes required, format, range or unique",
        );
        return None;
    }
    let format = pattern == Pattern::Format;
    if !format && (e.pattern.is_some() || e.named.is_some()) {
        at.refuse("pattern", "pattern and named go with format");
    }
    match pattern {
        Pattern::Format => match (e.pattern, e.named) {
            (Some(p), None) => Some(CheckSpec::Format(FormatSpec::Pattern(p))),
            (None, Some(n)) => Some(CheckSpec::Format(FormatSpec::Named(n))),
            _ => {
                at.refuse("check", "a format needs one of pattern or named");
                None
            }
        },
        Pattern::Range => {
            let (min, max) = (e.min.as_ref(), e.max.as_ref());
            if min.is_none() && max.is_none() {
                at.refuse("check", "a range needs min, max or both");
                return None;
            }
            Some(CheckSpec::Range {
                min: min.map(|t| t.0.clone()),
                max: max.map(|t| t.0.clone()),
            })
        }
        Pattern::Unique => Some(CheckSpec::Unique),
        _ => Some(CheckSpec::Required),
    }
}

fn text_name(
    name: Option<&String>,
    key: &str,
    texts: &std::collections::BTreeMap<String, Localized>,
    at: &mut Place<'_>,
) -> Option<String> {
    match name {
        None => {
            at.refuse(key, "a check needs its alert and label (names under texts)");
            None
        }
        Some(n) if !texts.contains_key(n) => {
            at.refuse(key, &format!("no text `{n}` under texts"));
            None
        }
        Some(n) => Some(n.clone()),
    }
}

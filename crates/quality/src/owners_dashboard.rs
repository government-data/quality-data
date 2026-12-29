//! A table's link to the owners' dashboard (decision 0112, ruling 10):
//! the table's global rules (`reglas_globales.yaml`) name which of their
//! `references` is the owners' directory, by its key, and which field of
//! the table holds the owner code:
//!
//! ```yaml
//! references:
//!   asesores: { dataset: asesores, key: CodigoEscalaAsesor }
//! owners_dashboard:
//!   reference: asesores
//!   field: CodAsesor
//! ```
//!
//! Each owner then sees their records with errors, gets the campaigns and
//! is in the owners' dashboard. The old `owner` (`advisor`) role of a
//! mapping's field is read for one version as the same link
//! (`owner_role_is_parameter`); both at once are refused.
//!
//! Whatever reads the owner field reads it from a mapping this module
//! [`apply`]-ed the link to ([`Mapping::owner_field`]); the linked field is
//! grouped as a dimension, as the old role required it to be.

use quality_rules::model::{parse, RulesFile, GLOBAL_FILE};

use crate::catalog::CatalogSnapshot;
use crate::mapping::{FieldRole, Mapping, MappingError};

/// The link as the global rules (or an old mapping) say it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    /// The reference's name in the global rules; none for the old role.
    pub reference: Option<String>,
    /// The dataset and key that reference reads; none for the old role.
    pub directory: Option<String>,
    pub key: Option<String>,
    /// The table's field holding the owner code.
    pub field: String,
    /// Said by the mapping's old `owner` role, not by the global rules.
    pub legacy: bool,
}

/// The global rules' YAML among a dataset's rules files, if it has them.
pub fn global_rules<'a, I>(files: I) -> Option<&'a str>
where
    I: IntoIterator<Item = (&'a str, &'a str)>,
{
    files
        .into_iter()
        .find(|(file, _)| *file == GLOBAL_FILE)
        .map(|(_, yaml)| yaml)
}

/// The link the global rules declare, through their references; none if
/// they do not read or say none. A reference they do not have leaves the
/// directory and key unknown (lint says why).
pub fn declared(globals: &str) -> Option<Link> {
    let file: RulesFile = parse(globals).ok()?;
    declared_in(&file)
}

fn declared_in(file: &RulesFile) -> Option<Link> {
    let link = &file.owners_dashboard.as_ref()?.value;
    let reference = file.references.get(&link.reference.value);
    Some(Link {
        reference: Some(link.reference.value.clone()),
        directory: reference.map(|r| r.dataset.value.clone()),
        key: reference.map(|r| r.key.value.clone()),
        field: link.field.value.clone(),
        legacy: false,
    })
}

/// The table's link: its global rules', else its mapping's old role.
pub fn link(mapping: &Mapping, globals: Option<&str>) -> Option<Link> {
    globals.and_then(declared).or_else(|| {
        mapping.owner_role().map(|field| Link {
            reference: None,
            directory: None,
            key: None,
            field: field.to_string(),
            legacy: true,
        })
    })
}

/// `mapping` with its global rules' link: the linked field (one of the
/// mapping's) is its owner field and a dimension. Without one, the old
/// role, if any, stays the owner field.
pub fn apply(mapping: &mut Mapping, globals: Option<&str>) {
    let Some(link) = globals.and_then(declared) else {
        return;
    };
    let Some(field) = mapping.fields.get_mut(&link.field) else {
        return;
    };
    if !field.value.roles.contains(&FieldRole::Dimension) {
        field.value.roles.push(FieldRole::Dimension);
    }
    mapping.owners_link = Some(link.field);
}

/// A snapshot's mapping with its link applied.
pub fn mapping_of(snapshot: &CatalogSnapshot) -> Result<Mapping, MappingError> {
    let mut mapping = Mapping::parse(&snapshot.mapping)?;
    let files = snapshot
        .rules
        .iter()
        .map(|r| (r.file.as_str(), r.yaml.as_str()));
    apply(&mut mapping, global_rules(files));
    Ok(mapping)
}

/// The refusal of a link to a field the directory does not register as an
/// owner code's field (`owners.code_fields`), at the map form's publish and
/// at the table's properties: 422, naming the field and the registered ones.
pub const NOT_REGISTERED: &str = "owners_field_not_registered";

/// The owners' directory among `mappings` (one per installation): its
/// dataset and key.
pub fn directory<'a, I>(mappings: I) -> Option<(String, String)>
where
    I: IntoIterator<Item = (&'a str, &'a Mapping)>,
{
    mappings
        .into_iter()
        .find(|(_, m)| m.is_owners_directory())
        .and_then(|(d, m)| Some((d.to_string(), m.key.first()?.clone())))
}

/// The global rules' references that read the directory (`dir`, its
/// dataset and key) whole, by its key and with no `where`: those a link may
/// name. A table whose rules have none (and no link) has nothing to link
/// (decision 0112, as built: the link is offered only where the rules
/// already read the directory).
pub fn references_to(globals: Option<&str>, dir: (&str, &str)) -> Vec<String> {
    let Some(file) = globals.and_then(|g| parse(g).ok()) else {
        return Vec::new();
    };
    file.references
        .iter()
        .filter(|(_, r)| r.dataset.value == dir.0 && r.key.value == dir.1 && r.filter.is_none())
        .map(|(name, _)| name.clone())
        .collect()
}

/// The join a table's rules already say: a `domain` rule checking one
/// field against one of `references` by `key` (`in: { reference:
/// asesores.CodigoEscalaAsesor }`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Joined {
    pub field: String,
    pub reference: String,
    /// The rule's id, to say why.
    pub rule: String,
}

/// The join of `files` (the table's rules files' YAML) to the directory
/// through `references`, when exactly one field is joined to them by the
/// directory's `key` (a domain rule or an `in_reference` expression, as
/// [`crate::relations::uses`] reads them; a domain rule is named first);
/// none when no rule says it or rules name different fields.
pub fn joined<'a, I>(files: I, references: &[String], key: &str) -> Option<Joined>
where
    I: IntoIterator<Item = &'a str>,
{
    let declared: Vec<crate::relations::Declared> = references
        .iter()
        .map(|name| crate::relations::Declared {
            name: name.clone(),
            dataset: String::new(),
            key: key.to_owned(),
            filter: None,
        })
        .collect();
    let found = crate::relations::uses(files, &declared);
    let first = found.first()?;
    if !found.iter().all(|u| u.field == first.field) {
        return None;
    }
    let named = found.iter().find(|u| u.domain).unwrap_or(first);
    Some(Joined {
        field: named.field.clone(),
        reference: named.reference.clone(),
        rule: named.rule.clone(),
    })
}

/// What does not hold in `dataset`'s link against the installation's
/// directory (`dir`, its dataset and key), each as its reason:
/// `owner_without_directory`, `owners_dashboard_not_directory` (the
/// reference reads another dataset), `owners_dashboard_key` (not by the
/// directory's key), `owners_dashboard_self` (the directory links to
/// itself), `owner_role_and_dashboard` (the old role and the link at once).
/// The rest (a reference not there, a field not text) is lint's.
pub fn problems(
    dataset: &str,
    mapping: &Mapping,
    globals: Option<&str>,
    dir: Option<(&str, &str)>,
) -> Vec<&'static str> {
    let mut out = Vec::new();
    let declared = globals.and_then(declared);
    if declared.is_some() && mapping.owner_role().is_some() {
        out.push("owner_role_and_dashboard");
    }
    let Some(link) = declared.or_else(|| link(mapping, None)) else {
        return out;
    };
    let Some((directory, key)) = dir else {
        out.push("owner_without_directory");
        return out;
    };
    if directory == dataset {
        out.push("owners_dashboard_self");
        return out;
    }
    if link.legacy {
        return out;
    }
    if link.directory.as_deref().is_some_and(|d| d != directory) {
        out.push("owners_dashboard_not_directory");
    } else if link.key.as_deref().is_some_and(|k| k != key) {
        out.push("owners_dashboard_key");
    }
    out
}

/// A YAML scalar: plain when it reads as that text, else quoted.
fn scalar(s: &str) -> String {
    let plain = !s.is_empty()
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && s.chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && !["true", "false", "null", "yes", "no", "on", "off", "y", "n"]
            .contains(&s.to_ascii_lowercase().as_str());
    if plain {
        s.to_owned()
    } else {
        serde_json::Value::String(s.to_owned()).to_string()
    }
}

/// The top-level block starting with `key:` (its line and the lines
/// indented under it, blank ones inside it included): its line range.
fn block(lines: &[String], key: &str) -> Option<(usize, usize)> {
    let start = lines
        .iter()
        .position(|l| l.strip_prefix(key).is_some_and(|r| r.starts_with(':')))?;
    let mut end = start + 1;
    let mut last = start + 1;
    while end < lines.len() {
        let l = &lines[end];
        if l.trim().is_empty() {
            end += 1;
            continue;
        }
        if !l.starts_with([' ', '\t']) {
            break;
        }
        end += 1;
        last = end;
    }
    Some((start, last))
}

/// The link asked for by the table's properties: the directory's dataset
/// and key and the table's field.
#[derive(Debug, Clone, Copy)]
pub struct Asked<'a> {
    pub directory: &'a str,
    pub key: &'a str,
    pub field: &'a str,
    /// Which of the references reading the directory the link names, when
    /// the file has several; none: the first.
    pub reference: Option<&'a str>,
}

/// The global rules `globals` (none: a new file for `dataset`) with the
/// link set to `asked`, or taken out (`None`). The link names a reference
/// already reading the directory whole by its key; without one, one is
/// added under `references:`, named as the directory (or, that name taken,
/// `<directory>_owners`). A link already written is replaced where it
/// stands (a new one goes at the end; the same link leaves the text as it
/// is), so a file the entity ordered keeps its order. Other lines stay as
/// written. `Err` names why: `globals` (they do not read), `references`
/// (written as one flow line).
pub fn with_link(
    dataset: &str,
    globals: Option<&str>,
    asked: Option<Asked<'_>>,
) -> Result<String, &'static str> {
    let text = globals.unwrap_or("");
    let file = match globals {
        Some(g) => Some(parse(g).map_err(|_| "globals")?),
        None => None,
    };
    let mut lines: Vec<String> = if globals.is_some() {
        text.lines().map(str::to_owned).collect()
    } else {
        vec![format!("dataset: {}", scalar(dataset))]
    };
    let Some(asked) = asked else {
        if let Some((start, end)) = block(&lines, "owners_dashboard") {
            lines.drain(start..end);
        }
        while lines.last().is_some_and(|l| l.trim().is_empty()) {
            lines.pop();
        }
        return finish(lines);
    };
    let found = file.as_ref().and_then(|f| {
        f.references
            .iter()
            .filter(|(_, r)| {
                r.dataset.value == asked.directory && r.key.value == asked.key && r.filter.is_none()
            })
            .find(|(name, _)| asked.reference.is_none_or(|n| n == name.as_str()))
            .map(|(name, _)| name.clone())
    });
    let name = match found {
        Some(name) => {
            let same = file
                .as_ref()
                .and_then(|f| f.owners_dashboard.as_ref())
                .is_some_and(|o| {
                    o.value.reference.value == name && o.value.field.value == asked.field
                });
            if same {
                return Ok(text.to_owned());
            }
            name
        }
        None => {
            let taken = |n: &str| file.as_ref().is_some_and(|f| f.references.contains_key(n));
            let name = if taken(asked.directory) {
                format!("{}_owners", asked.directory)
            } else {
                asked.directory.to_owned()
            };
            let entry = format!(
                "{}: {{ dataset: {}, key: {} }}",
                scalar(&name),
                scalar(asked.directory),
                scalar(asked.key)
            );
            add_reference(&mut lines, &entry)?;
            name
        }
    };
    let link = [
        "owners_dashboard:".to_owned(),
        format!("  reference: {}", scalar(&name)),
        format!("  field: {}", scalar(asked.field)),
    ];
    match block(&lines, "owners_dashboard") {
        Some((start, end)) => {
            lines.splice(start..end, link);
        }
        None => {
            while lines.last().is_some_and(|l| l.trim().is_empty()) {
                lines.pop();
            }
            lines.push(String::new());
            lines.extend(link);
        }
    }
    finish(lines)
}

/// The lines as a file, checked to read.
fn finish(lines: Vec<String>) -> Result<String, &'static str> {
    let mut out = lines.join("\n");
    out.push('\n');
    parse(&out).map_err(|_| "globals")?;
    Ok(out)
}

/// `entry` as a reference of the file: under its `references:` block, or
/// in a new one at its end.
fn add_reference(lines: &mut Vec<String>, entry: &str) -> Result<(), &'static str> {
    match block(lines, "references") {
        Some((start, end)) => {
            let rest = lines[start]["references:".len()..].trim();
            // An empty flow map (`references: {}`, as the map form and the
            // skeleton write it) is no reference yet: the key opens a block.
            if let Some(after) = rest.strip_prefix("{}") {
                let after = after.trim();
                if !(after.is_empty() || after.starts_with('#')) {
                    return Err("references");
                }
                lines[start] = match after {
                    "" => "references:".to_owned(),
                    comment => format!("references: {comment}"),
                };
                lines.insert(start + 1, format!("  {entry}"));
                return Ok(());
            }
            if !(rest.is_empty() || rest.starts_with('#')) {
                return Err("references");
            }
            let indent: String = lines[start + 1..end]
                .iter()
                .find(|l| !l.trim().is_empty())
                .map(|l| l.chars().take_while(|c| *c == ' ').collect())
                .unwrap_or_else(|| "  ".into());
            lines.insert(end, format!("{indent}{entry}"));
        }
        None => {
            lines.push(String::new());
            lines.push("references:".into());
            lines.push(format!("  {entry}"));
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "owners_dashboard_tests.rs"]
mod tests;

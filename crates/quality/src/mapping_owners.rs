//! A mapping's owners' directory section and the entity's words for its
//! owners, groups and records (decision 0112).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The owners' directory section of a mapping (decision 0112).
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Owners {
    /// The entity's words, per language; a word left out keeps its default
    /// (responsable / grupo / registro, owner / group / record).
    #[serde(default)]
    pub labels: OwnerLabels,
    /// The names a table's field holding the owner code goes by
    /// (`[CodAsesor, CodigoAsesor]`): the map form proposes the owners'
    /// link only for a column so named, compared without case nor
    /// separators; none registered, the form offers no link.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub code_fields: Vec<String>,
}

/// The most names `code_fields` may register.
pub const MAX_CODE_FIELDS: usize = 20;

/// A name compared as the map form's proposal compares it: without case
/// nor separators (`Cod_Asesor` = `codasesor`).
fn plain(name: &str) -> String {
    name.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Whether a table's field may be linked to the owners' dashboard: its
/// name, or its source column's, is one of `names` (the directory's
/// `owners.code_fields`), compared without case nor separators, as the
/// map form proposes it. None registered, no field may.
pub fn code_field_registered(names: &[String], field: &str, column: Option<&str>) -> bool {
    let wanted = |n: &str| {
        let n = plain(n);
        !n.is_empty() && names.iter().any(|r| plain(r) == n)
    };
    wanted(field) || column.is_some_and(wanted)
}

/// A registered name: 1 to 128 letters, digits and `_`, starting with a
/// letter or `_`.
pub fn valid_code_field(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && name.len() <= 128
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The words of each language.
#[derive(
    Debug, Clone, PartialEq, Eq, Default, Deserialize, Serialize, JsonSchema, utoipa::ToSchema,
)]
#[serde(deny_unknown_fields)]
pub struct OwnerLabels {
    #[serde(default)]
    pub es: Words,
    #[serde(default)]
    pub en: Words,
}

/// The six words: an owner, owners, a group, groups, a record, records.
#[derive(
    Debug, Clone, PartialEq, Eq, Default, Deserialize, Serialize, JsonSchema, utoipa::ToSchema,
)]
#[serde(deny_unknown_fields)]
pub struct Words {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owners: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub groups: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub records: Option<String>,
}

/// The old role names a mapping's text still uses (decision 0112, ruling
/// 1: read for one version), each once: `advisor`, `advisor_office`,
/// `advisor_email`, for a warning.
pub fn renamed_roles(yaml: &str) -> Vec<&'static str> {
    let mut out = Vec::new();
    for line in yaml.lines().filter(|l| l.contains("roles")) {
        let words = line.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'));
        for w in words {
            let old = match w {
                "advisor" => "advisor",
                "advisor_office" => "advisor_office",
                "advisor_email" => "advisor_email",
                _ => continue,
            };
            if !out.contains(&old) {
                out.push(old);
            }
        }
    }
    out
}

/// The longest label, in characters.
pub const MAX_LABEL: usize = 40;

/// The six words' names, in order.
pub const LABEL_WORDS: [&str; 6] = ["owner", "owners", "group", "groups", "record", "records"];

/// The default words (decision 0112, ruling 6).
const DEFAULT_ES: [&str; 6] = [
    "responsable",
    "responsables",
    "grupo",
    "grupos",
    "registro",
    "registros",
];
const DEFAULT_EN: [&str; 6] = ["owner", "owners", "group", "groups", "record", "records"];

pub(super) fn valid_label(value: &str) -> bool {
    let t = value.trim();
    !t.is_empty()
        && t.chars().count() <= MAX_LABEL
        && !t
            .chars()
            .any(|c| c.is_control() || matches!(c, '<' | '>' | '{' | '}' | '&' | '"' | '`'))
}

impl Words {
    /// `(word, value)` of those set, in [`LABEL_WORDS`]' order.
    pub fn iter(&self) -> impl Iterator<Item = (&'static str, &String)> {
        LABEL_WORDS
            .iter()
            .zip([
                &self.owner,
                &self.owners,
                &self.group,
                &self.groups,
                &self.record,
                &self.records,
            ])
            .filter_map(|(w, v)| v.as_ref().map(|v| (*w, v)))
    }

    fn filled(self, defaults: [&str; 6]) -> Self {
        let pick = |v: Option<String>, d: &str| {
            Some(
                v.map(|v| v.trim().to_string())
                    .unwrap_or_else(|| d.to_string()),
            )
        };
        Self {
            owner: pick(self.owner, defaults[0]),
            owners: pick(self.owners, defaults[1]),
            group: pick(self.group, defaults[2]),
            groups: pick(self.groups, defaults[3]),
            record: pick(self.record, defaults[4]),
            records: pick(self.records, defaults[5]),
        }
    }
}

impl OwnerLabels {
    /// Every word set, the defaults where none was given.
    pub fn filled(self) -> Self {
        Self {
            es: self.es.filled(DEFAULT_ES),
            en: self.en.filled(DEFAULT_EN),
        }
    }

    /// `(locale, word, value)` of every word set.
    pub fn rows(&self) -> Vec<(&'static str, &'static str, String)> {
        let mut out = Vec::new();
        for (locale, words) in [("es", &self.es), ("en", &self.en)] {
            out.extend(words.iter().map(|(w, v)| (locale, w, v.clone())));
        }
        out
    }
}

#[cfg(test)]
mod code_field_tests {
    use super::code_field_registered;

    fn names(n: &[&str]) -> Vec<String> {
        n.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn a_registered_name_without_case_nor_separators() {
        let n = names(&["CodAsesor", "CodigoAsesor"]);
        assert!(code_field_registered(&n, "CodAsesor", None));
        assert!(code_field_registered(&n, "cod_asesor", None));
        assert!(code_field_registered(&n, "CODIGO_ASESOR", None));
        assert!(!code_field_registered(&n, "CodOficina", None));
    }

    #[test]
    fn its_source_column_counts_too() {
        let n = names(&["CodAsesor"]);
        assert!(code_field_registered(&n, "asesor", Some("Cod_Asesor")));
        assert!(!code_field_registered(&n, "asesor", Some("Oficina")));
    }

    #[test]
    fn none_registered_none_may() {
        assert!(!code_field_registered(&[], "CodAsesor", Some("CodAsesor")));
        assert!(!code_field_registered(&names(&["_"]), "_", None));
    }
}

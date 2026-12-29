//! A dataset's mapping (decision 0020): its fields, each with the source
//! column it reads, its type in silver and its semantic type. The rules
//! name the fields; the mapping connects them to whatever the source calls
//! them, so the same rules serve another source with another mapping.
//! Its fields can take roles, which switch charts on (decision 0031).

use std::collections::{BTreeMap, BTreeSet};

use quality_rules::check::{FieldType, Schema};
use quality_rules::{At, ParseError, Position};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[path = "mapping_load.rs"]
mod load_section;
pub use load_section::{
    Corrections, Incremental, Keyed, Load, LoadStrategy, Reload, ReloadEvery, MAX_OVERLAP_DAYS,
};
#[path = "mapping_derived.rs"]
mod derived_section;
pub use derived_section::{Derived, NOT_DERIVED};
#[path = "mapping_owners.rs"]
mod owners_section;
use owners_section::valid_label;
pub use owners_section::{
    code_field_registered, renamed_roles, valid_code_field, OwnerLabels, Owners, Words,
    LABEL_WORDS, MAX_CODE_FIELDS, MAX_LABEL,
};

#[derive(Debug, Clone, PartialEq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Mapping {
    /// The dataset, as its rules name it.
    pub dataset: At<String>,
    /// What the dataset holds, for whoever reads its rules.
    pub description: Option<String>,
    /// The source's extract the dataset reads (its bronze table).
    pub source: At<String>,
    /// Where an extraction reads it: a source by name and its table
    /// (decision 0036).
    pub from: Option<At<ReadFrom>>,
    /// The fields that identify a record.
    #[serde(default)]
    pub key: Vec<String>,
    /// Present on the owners' directory (decision 0112): the dataset whose
    /// key is the owner code, with the entity's words for owners, groups
    /// and records. One per installation.
    #[serde(default)]
    pub owners: Option<Owners>,
    /// Field → where it comes from and what it is.
    pub fields: BTreeMap<String, At<FieldMapping>>,
    /// Field → an expression over the fields (decision 0114, amendment of
    /// 2026-12-27, ruling 7): a silver column of its own.
    #[serde(default)]
    pub derived: BTreeMap<String, At<Derived>>,
    /// The field linked to the owners' dashboard (decision 0112, ruling
    /// 10): not written in the mapping but in the table's global rules
    /// (`owners_dashboard`), set by [`crate::owners_dashboard::apply`].
    #[serde(skip)]
    pub owners_link: Option<String>,
    /// Whether the dataset gets a dashboard of its own in BI, `Quality ·
    /// <Tabla>` (decision 0111, point 5); absent = true.
    #[serde(default)]
    pub dashboard: Option<bool>,
    /// The bucket its layers live in (decision 0114, layers per bucket): a
    /// data bucket marked for layers; absent = the platform's `qd-lake`.
    /// Chosen when first mapped, never changed after.
    #[serde(default)]
    pub bucket: Option<String>,
}

impl Mapping {
    /// Whether the dataset has its own dashboard (absent = on).
    pub fn dashboard_shown(&self) -> bool {
        self.dashboard.unwrap_or(true)
    }
}

/// A source's table, as an extraction reads it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReadFrom {
    /// The source's name (Settings → Sources).
    pub source: String,
    /// `table`, `schema.table` or `database.schema.table`, as the source
    /// names it.
    pub table: String,
    /// Only the rows of a date window before the cut (decision 0100).
    pub window: Option<Window>,
    /// How each cut loads the table (decision 0109): the whole table or
    /// window (the default), or only what came since the last load.
    pub load: Option<Load>,
}

/// The longest window, in days: ten years.
pub const MAX_WINDOW_DAYS: u32 = 3660;

/// The rows an extraction reads: those whose `field` falls in the `days`
/// before the cut, the day before included and the cut's own day left out
/// (decision 0100). The bounds come from the cut's date, never the clock.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Window {
    /// A mapped field of type date (a source date or timestamp).
    pub field: String,
    /// How many days before the cut: 1 to 3660.
    #[schemars(range(min = 1, max = 3660))]
    pub days: u32,
}

#[derive(Debug, Clone, PartialEq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FieldMapping {
    /// The source's column.
    pub column: String,
    /// What the field holds: the dataset's documentation, field by field.
    pub description: Option<String>,
    #[serde(rename = "type")]
    pub kind: Kind,
    pub semantic: Option<Semantic>,
    /// What the field is for in the charts (decision 0031): proposed by the
    /// map job, confirmed by a steward with the mapping.
    #[serde(default)]
    pub roles: Vec<FieldRole>,
    /// How much the field weighs in a record's ICD (decision 0057).
    #[serde(default)]
    pub priority: Priority,
    /// Its value loses validity over time (contact, income): timeliness
    /// counts in its ICD (decision 0057).
    #[serde(default)]
    pub expires: bool,
    /// An amount that "Allows negatives" (decision 0111, ruling 5): the
    /// map form proposes no non-negative validation for it.
    #[serde(default)]
    pub negatives: bool,
    /// On the field holding the `active` role, the values that make a
    /// record active, compared trimmed and in upper case (decision 0058).
    #[serde(default)]
    pub active_values: Vec<String>,
}

/// A field's priority: its weight in a record's ICD (decision 0057).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Priority {
    Critical,
    High,
    /// Until a steward sets one: every field weighs the same.
    #[default]
    Medium,
    Low,
}

impl Priority {
    /// Its weight: critical 4, high 3, medium 2, low 1.
    pub fn weight(self) -> u8 {
        match self {
            Self::Critical => 4,
            Self::High => 3,
            Self::Medium => 2,
            Self::Low => 1,
        }
    }
}

/// A field's role, which switches charts on (decision 0031).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FieldRole {
    /// Part of the key of the entity the dataset describes (decision 0022).
    Entity,
    /// A group: a field results are grouped by (group, owner, channel).
    Dimension,
    /// The segment: client type, loan type. One field.
    Segment,
    /// The date of the last update. One field, a date.
    Updated,
    /// The amount outliers are sought in. One field, a number.
    OutlierAmount,
    /// A variable whose drift between cuts is measured; a number.
    Drift,
    /// Says whether a record is active, by its `active_values`: the SFC
    /// indicator's population (decisions 0058 and 0104). One field, text.
    Active,
    /// The record's owner (decisions 0098 and 0112), as old mappings say
    /// it: read for one version as the table's `owners_dashboard` in its
    /// global rules, which replaces it (decision 0112, ruling 10). A
    /// dimension field whose groups are owner codes. One field, text, also
    /// a dimension. `advisor` is its older name (ruling 1).
    #[serde(alias = "advisor")]
    Owner,
    /// On the owners' directory (decision 0112): the owner's group. One
    /// field, text; the dataset's key is the owner code. Was
    /// `advisor_office`.
    #[serde(alias = "advisor_office")]
    OwnerGroup,
    /// On the owners' directory (decision 0112): the owner's e-mail, which
    /// links a person to their owner code. One field, text. Was
    /// `advisor_email`.
    #[serde(alias = "advisor_email")]
    OwnerEmail,
    /// Who a record is, for whoever corrects it (the ruling of 2026-12-08
    /// on decision 0098): the kind of the holder's identity document. One
    /// field. Shown, with the other two, only in the owners' records to
    /// correct, to those who read the owner's rows.
    DocumentType,
    /// The number of the holder's identity document. One field.
    DocumentNumber,
    /// The holder's name: one field, or several (given names, surnames)
    /// joined by a space in the order the mapping writes them.
    DisplayName,
}

impl FieldRole {
    /// Its name in a mapping and in a chart's needs.
    pub fn name(self) -> &'static str {
        match self {
            Self::Entity => "entity",
            Self::Dimension => "dimension",
            Self::Segment => "segment",
            Self::Updated => "updated",
            Self::OutlierAmount => "outlier_amount",
            Self::Drift => "drift",
            Self::Active => "active",
            Self::Owner => "owner",
            Self::OwnerGroup => "owner_group",
            Self::OwnerEmail => "owner_email",
            Self::DocumentType => "document_type",
            Self::DocumentNumber => "document_number",
            Self::DisplayName => "display_name",
        }
    }

    /// Held by one field at most.
    fn single(self) -> bool {
        matches!(
            self,
            Self::Segment
                | Self::Updated
                | Self::OutlierAmount
                | Self::Active
                | Self::Owner
                | Self::OwnerGroup
                | Self::OwnerEmail
                | Self::DocumentType
                | Self::DocumentNumber
        )
    }

    /// The type its field must have, if one.
    fn kind(self) -> Option<Kind> {
        match self {
            Self::Updated => Some(Kind::Date),
            Self::OutlierAmount | Self::Drift => Some(Kind::Number),
            Self::Active | Self::Owner | Self::OwnerGroup | Self::OwnerEmail => Some(Kind::Text),
            _ => None,
        }
    }
}

/// The field's type in silver: what its values are compared as.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// Codes are text, so their leading zeros survive (decision 0033).
    Text,
    Number,
    Date,
    Boolean,
}

/// What the values mean, inferred by the map job and confirmed by people.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Semantic {
    Document,
    Email,
    Mobile,
    Amount,
    Code,
    FreeText,
    Flag,
}

impl Semantic {
    /// Its name as the mapping writes it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Document => "document",
            Self::Email => "email",
            Self::Mobile => "mobile",
            Self::Amount => "amount",
            Self::Code => "code",
            Self::FreeText => "free_text",
            Self::Flag => "flag",
        }
    }
}

/// Something in a mapping that does not hold together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MappingError {
    Parse(ParseError),
    /// A key field that is not among the fields.
    UnknownKey {
        field: String,
    },
    /// Two fields read the same column.
    SameColumn {
        column: String,
        at: Position,
    },
    /// `from` names no valid source or table.
    ReadFrom {
        at: Position,
    },
    /// `from.window` names no mapped date field, or its days are not 1 to
    /// 3660 (decision 0100).
    Window {
        at: Position,
    },
    /// `from.load` is `incremental` without a window, or on another field
    /// than the window's, or its overlap is over 31 days (decision 0109).
    Load {
        at: Position,
    },
    /// A role one field at most may hold, held by a second.
    OneField {
        role: FieldRole,
        field: String,
        at: Position,
    },
    /// A role on a field of a type it cannot have.
    RoleType {
        role: FieldRole,
        field: String,
        at: Position,
    },
    /// The `active` field without `active_values`, or `active_values` on
    /// another field.
    ActiveValues {
        field: String,
        at: Position,
    },
    /// The `owner` field without the `dimension` role (decision 0098).
    OwnerDimension {
        field: String,
        at: Position,
    },
    /// An owner's group or e-mail on a dataset whose key is not one
    /// field, the owner code (decision 0098).
    OwnerKey {
        field: String,
        at: Position,
    },
    /// The `owners:` section on a dataset whose key is not one field, or
    /// one of its labels empty, too long or with markup, or `code_fields`
    /// not names (or repeated, or too many) (decision 0112).
    Owners {
        field: String,
    },
    /// `bucket` names no bucket that could hold layers (decision 0114,
    /// layers per bucket).
    Bucket {
        bucket: String,
    },
    /// A derived field named as a mapped one, or whose expression does not
    /// parse over the mapped fields (`code`: `derived_syntax`,
    /// `derived_unknown_field`, `derived_function`, `derived_name`).
    Derived {
        field: String,
        code: &'static str,
        at: Position,
    },
}

impl Mapping {
    pub fn parse(yaml: &str) -> Result<Self, MappingError> {
        let mapping: Self = serde_saphyr::from_str(yaml).map_err(|e| {
            MappingError::Parse(ParseError {
                at: e.location().map(|l| Position {
                    line: l.line(),
                    column: l.column(),
                }),
                message: e.to_string().lines().next().unwrap_or_default().to_string(),
            })
        })?;
        mapping.check()?;
        Ok(mapping)
    }

    fn check(&self) -> Result<(), MappingError> {
        if let Some(b) = &self.bucket {
            if crate::layers_bucket::Catalogs::of(Some(b)).is_none() {
                return Err(MappingError::Bucket { bucket: b.clone() });
            }
        }
        if let Some(field) = self.key.iter().find(|k| !self.fields.contains_key(*k)) {
            return Err(MappingError::UnknownKey {
                field: field.clone(),
            });
        }
        if let Some(from) = self.from.as_ref().filter(|f| !f.value.is_valid()) {
            return Err(MappingError::ReadFrom { at: from.at });
        }
        if let Some(from) = &self.from {
            if !self.window_is_valid(&from.value) {
                return Err(MappingError::Window { at: from.at });
            }
            if !from.value.load_is_valid() || !self.keyed_is_valid(&from.value) {
                return Err(MappingError::Load { at: from.at });
            }
        }
        let mut seen = BTreeMap::new();
        for f in self.fields.values() {
            if seen.insert(f.value.column.to_lowercase(), ()).is_some() {
                return Err(MappingError::SameColumn {
                    column: f.value.column.clone(),
                    at: f.at,
                });
            }
        }
        self.check_derived()?;
        self.check_roles()
    }

    /// Each derived field: a name of its own, an expression over the
    /// mapped fields.
    fn check_derived(&self) -> Result<(), MappingError> {
        for (name, d) in &self.derived {
            let fail = |code| MappingError::Derived {
                field: name.clone(),
                code,
                at: d.at,
            };
            let plain = !name.is_empty()
                && !name.starts_with('_')
                && name.chars().all(|c| c.is_alphanumeric() || c == '_');
            if !plain || self.fields.keys().any(|f| f.eq_ignore_ascii_case(name)) {
                return Err(fail("derived_name"));
            }
            self.derived_sql(name).map_err(|e| fail(e.code()))?;
        }
        Ok(())
    }

    /// A derived field's expression as Trino SQL over the typed fields of
    /// the relation `s`, and the fields it reads.
    pub fn derived_sql(
        &self,
        name: &str,
    ) -> Result<crate::derived_expr::Parsed, crate::derived_expr::ExprError> {
        let d = self
            .derived
            .get(name)
            .ok_or_else(|| crate::derived_expr::ExprError::UnknownField(name.into()))?;
        let field = |f: &str| {
            self.fields
                .contains_key(f)
                .then(|| format!("s.\"{}\"", f.replace('"', "\"\"")))
        };
        crate::derived_expr::parse(&d.value.expr, &field)
    }

    fn check_roles(&self) -> Result<(), MappingError> {
        let mut held = BTreeSet::new();
        for (name, f) in &self.fields {
            for &role in &f.value.roles {
                let error = |e: fn(FieldRole, String, Position) -> MappingError| {
                    Err(e(role, name.clone(), f.at))
                };
                if role.kind().is_some_and(|k| k != f.value.kind) {
                    return error(|role, field, at| MappingError::RoleType { role, field, at });
                }
                if role.single() && !held.insert(role) {
                    return error(|role, field, at| MappingError::OneField { role, field, at });
                }
            }
            let values = &f.value.active_values;
            let wrong = if f.value.roles.contains(&FieldRole::Active) {
                values.is_empty() || values.iter().any(|v| v.trim().is_empty())
            } else {
                !values.is_empty()
            };
            if wrong {
                return Err(MappingError::ActiveValues {
                    field: name.clone(),
                    at: f.at,
                });
            }
            self.check_owner(name, f)?;
        }
        self.check_owners()
    }

    /// The owners' directory is keyed by the owner code alone; its labels
    /// are words (decision 0112).
    fn check_owners(&self) -> Result<(), MappingError> {
        let Some(owners) = &self.owners else {
            return Ok(());
        };
        if self.key.len() != 1 {
            return Err(MappingError::Owners {
                field: "key".into(),
            });
        }
        let mut seen = std::collections::BTreeSet::new();
        if owners.code_fields.len() > owners_section::MAX_CODE_FIELDS
            || owners.code_fields.iter().any(|n| {
                !owners_section::valid_code_field(n) || !seen.insert(n.to_ascii_lowercase())
            })
        {
            return Err(MappingError::Owners {
                field: "code_fields".into(),
            });
        }
        for (locale, labels) in [("es", &owners.labels.es), ("en", &owners.labels.en)] {
            for (word, value) in labels.iter() {
                if !valid_label(value) {
                    return Err(MappingError::Owners {
                        field: format!("labels.{locale}.{word}"),
                    });
                }
            }
        }
        Ok(())
    }

    /// The field whose values are the owner codes (decision 0112): the
    /// one the table's global rules link to the owners' dashboard, or the
    /// field with the old `owner` role (read for one version).
    pub fn owner_field(&self) -> Option<&str> {
        self.owners_link.as_deref().or_else(|| self.owner_role())
    }

    /// The field with the old `owner` (or `advisor`) role, if one.
    pub fn owner_role(&self) -> Option<&str> {
        self.fields
            .iter()
            .find(|(_, f)| f.value.roles.contains(&FieldRole::Owner))
            .map(|(name, _)| name.as_str())
    }

    /// Whether this is the owners' directory (decision 0112): it carries
    /// the `owners:` section, or, as the old mappings say it (one version,
    /// ruling 1), marks the owner's e-mail and is keyed by one field.
    pub fn is_owners_directory(&self) -> bool {
        self.key.len() == 1
            && (self.owners.is_some()
                || self
                    .fields
                    .values()
                    .any(|f| f.value.roles.contains(&FieldRole::OwnerEmail)))
    }

    /// The entity's words for owners, groups and records, the defaults
    /// filled where the mapping says none (decision 0112, ruling 6).
    pub fn owner_labels(&self) -> OwnerLabels {
        self.owners
            .as_ref()
            .map(|o| o.labels.clone())
            .unwrap_or_default()
            .filled()
    }

    /// The owner is a dimension; the owners' group and e-mail sit on
    /// a dataset keyed by the owner code alone (decision 0098).
    fn check_owner(&self, name: &str, f: &At<FieldMapping>) -> Result<(), MappingError> {
        let roles = &f.value.roles;
        let (field, at) = (name.to_string(), f.at);
        if roles.contains(&FieldRole::Owner) && !roles.contains(&FieldRole::Dimension) {
            return Err(MappingError::OwnerDimension { field, at });
        }
        let of_owners = [FieldRole::OwnerGroup, FieldRole::OwnerEmail];
        if of_owners.iter().any(|r| roles.contains(r)) && self.key.len() != 1 {
            return Err(MappingError::OwnerKey { field, at });
        }
        Ok(())
    }

    /// No window, or one on a mapped date field over 1 to 3660 days.
    fn window_is_valid(&self, from: &ReadFrom) -> bool {
        from.window.as_ref().is_none_or(|w| {
            (1..=MAX_WINDOW_DAYS).contains(&w.days)
                && self
                    .fields
                    .get(&w.field)
                    .is_some_and(|f| f.value.kind == Kind::Date)
        })
    }

    /// An `incremental` load's field (the window's, a mapped date) and
    /// source column, with its window's days and overlap (decision 0109).
    pub fn incremental(&self) -> Option<Incremental<'_>> {
        let from = &self.from.as_ref()?.value;
        let load = from.load.as_ref()?;
        if load.strategy != LoadStrategy::Incremental {
            return None;
        }
        let w = from.window.as_ref()?;
        let f = self.fields.get(&w.field)?;
        Some(Incremental {
            field: w.field.as_str(),
            column: f.value.column.as_str(),
            days: w.days,
            overlap_days: load.overlap_days,
            reload: load.reload.as_ref().map(|r| r.every),
            corrections: load.corrections,
        })
    }

    /// How each cut loads the table: `snapshot` unless the mapping says.
    pub fn strategy(&self) -> LoadStrategy {
        self.from
            .as_ref()
            .and_then(|f| f.value.load.as_ref())
            .map_or(LoadStrategy::Snapshot, |l| l.strategy)
    }

    /// An `upsert` or `cdc` load's key needs the mapping's `key`, and an
    /// `upsert`'s field a mapped date.
    fn keyed_is_valid(&self, from: &ReadFrom) -> bool {
        let Some(load) = &from.load else {
            return true;
        };
        match load.strategy {
            LoadStrategy::Upsert => {
                !self.key.is_empty()
                    && (load.version.is_some()
                        || load
                            .field
                            .as_ref()
                            .and_then(|f| self.fields.get(f))
                            .is_some_and(|f| f.value.kind == Kind::Date))
            }
            LoadStrategy::Cdc => !self.key.is_empty(),
            _ => true,
        }
    }

    /// An `upsert` or `cdc` load's key and changed field (decision 0109).
    pub fn keyed(&self) -> Option<Keyed<'_>> {
        let load = self.from.as_ref()?.value.load.as_ref()?;
        if !matches!(load.strategy, LoadStrategy::Upsert | LoadStrategy::Cdc) {
            return None;
        }
        let column = |f: &'_ str| self.fields.get(f).map(|m| m.value.column.as_str());
        let key = self
            .key
            .iter()
            .map(|k| Some((k.as_str(), column(k)?)))
            .collect::<Option<Vec<_>>>()?;
        let changed = match &load.field {
            Some(f) if load.strategy == LoadStrategy::Upsert => Some((f.as_str(), column(f)?)),
            _ => None,
        };
        Some(Keyed {
            strategy: load.strategy,
            key,
            changed,
            version: load
                .version
                .as_deref()
                .filter(|_| load.strategy == LoadStrategy::Upsert),
            overlap_days: load.overlap_days,
            reload: load.reload.as_ref().map(|r| r.every),
        })
    }

    /// The source column a window filters on, if the mapping has one.
    pub fn window_column(&self) -> Option<(&str, u32)> {
        let w = self.from.as_ref()?.value.window.as_ref()?;
        let f = self.fields.get(&w.field)?;
        Some((f.value.column.as_str(), w.days))
    }

    /// The roles its fields hold.
    pub fn roles(&self) -> BTreeSet<FieldRole> {
        self.fields
            .values()
            .flat_map(|f| f.value.roles.iter().copied())
            .collect()
    }

    /// The JSON Schema of a mapping file, for editors.
    pub fn json_schema() -> schemars::Schema {
        let mut schema = schemars::schema_for!(Mapping);
        schema.insert("title".into(), "Government Data dataset mapping".into());
        schema
    }

    /// The fields and types the rules compile against.
    pub fn schema(&self) -> Schema {
        let fields = self
            .fields
            .iter()
            .map(|(name, f)| {
                let t = match (f.value.kind, f.value.semantic) {
                    (Kind::Text, Some(Semantic::Email)) => FieldType::Email,
                    (Kind::Text, _) => FieldType::Text,
                    (Kind::Number, _) => FieldType::Number,
                    (Kind::Date, _) => FieldType::Date,
                    (Kind::Boolean, _) => FieldType::Boolean,
                };
                (name.clone(), t)
            })
            .chain(self.derived.iter().map(|(name, d)| {
                let t = match d.value.kind {
                    Kind::Text => FieldType::Text,
                    Kind::Number => FieldType::Number,
                    Kind::Date => FieldType::Date,
                    Kind::Boolean => FieldType::Boolean,
                };
                (name.clone(), t)
            }))
            .collect();
        let updated = self
            .fields
            .iter()
            .find(|(_, f)| f.value.roles.contains(&FieldRole::Updated))
            .map(|(name, _)| name.clone());
        Schema { fields, updated }
    }
}

/// Whether a mapping's column (or table) name and a name Trino lists are
/// the same: Trino lowercases every identifier, so a mapping written with
/// the source's own case matches its listing ignoring case.
pub fn same_name(mapped: &str, listed: &str) -> bool {
    mapped == listed || mapped.to_lowercase() == listed.to_lowercase()
}

impl ReadFrom {
    /// The table's schema and its name: `schema.table` gives both,
    /// `database.schema.table` the last two (that database is read by its
    /// own catalog, decision 0108).
    pub fn schema_and_table(&self) -> (Option<&str>, &str) {
        let parts: Vec<&str> = self.table.split('.').collect();
        match parts.as_slice() {
            [.., schema, table] => (Some(*schema), *table),
            _ => (None, &self.table),
        }
    }

    /// The database a full name `database.schema.table` gives, if any.
    pub fn database(&self) -> Option<&str> {
        let parts: Vec<&str> = self.table.split('.').collect();
        (parts.len() == 3).then(|| parts[0])
    }

    /// A source's name, and one to three parts of a table's name.
    pub fn is_valid(&self) -> bool {
        let parts: Vec<&str> = self.table.split('.').collect();
        crate::source::valid_name(&self.source)
            && parts.len() <= 3
            && parts.iter().all(|p| {
                !p.is_empty()
                    && p.len() <= 128
                    && p.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$' | b'#'))
            })
    }
}

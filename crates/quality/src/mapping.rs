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
    /// Field → where it comes from and what it is.
    pub fields: BTreeMap<String, At<FieldMapping>>,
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

/// The longest overlap an incremental load re-reads, in days.
pub const MAX_OVERLAP_DAYS: u32 = 31;

/// How a cut loads its table (decision 0109).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Load {
    pub strategy: LoadStrategy,
    /// The mapped date field the load advances by: an `incremental`
    /// one's window field (its own by default), an `upsert` one's field
    /// the source moves when it changes a row (required).
    pub field: Option<String>,
    /// The days before the last load an `incremental` load reads again,
    /// for rows that came late: 0 to 31.
    #[serde(default)]
    #[schemars(range(min = 0, max = 31))]
    pub overlap_days: u32,
    /// How an `incremental` load takes corrections at the source.
    #[serde(default)]
    pub corrections: Corrections,
    /// A cut that reads the whole window again, beside the corrections.
    pub reload: Option<Reload>,
    /// An `upsert`'s source column the source moves forward on every
    /// change, instead of a date `field`: SQL Server's `rowversion`, or an
    /// increasing integer. It need not be mapped.
    pub version: Option<String>,
}

/// The load strategies (decision 0109, point 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LoadStrategy {
    /// Each cut reads the whole table, or its window: its own copy.
    Snapshot,
    /// Each cut reads the whole table, or its window, and the lake keeps
    /// the newest cut only: earlier cuts are read at their snapshots.
    Replace,
    /// Each cut reads the days since the last accepted load, less the
    /// overlap; the window is read across the loads, one copy per row.
    Incremental,
    /// Each cut reads the rows whose `field` moved since the last accepted
    /// load, less the overlap; a cut reads each `key`'s newest row.
    Upsert,
    /// Each cut reads the changes the source's change log recorded since
    /// the last accepted load (SQL Server Change Tracking, PostgreSQL
    /// logical decoding), deletions too; a cut reads each `key`'s newest
    /// row, a deleted key none.
    Cdc,
}

/// How an `incremental` load takes corrections (decision 0109, point 1).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Corrections {
    /// A correction is a new row with its own date: nothing to detect.
    #[default]
    Reversal,
    /// Rows are rewritten or deleted in place: each cut compares the
    /// source's rows and hash per day of the window with the last
    /// accepted load's and reads again the days that differ (SQL Server).
    Fingerprint,
}

/// The whole window read again on the first cut of each period.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Reload {
    pub every: ReloadEvery,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReloadEvery {
    Weekly,
    Monthly,
}

/// An `upsert` or `cdc` load as a cut compiles it: read by key across
/// the loads since the last whole one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keyed<'a> {
    /// `Upsert` or `Cdc`.
    pub strategy: LoadStrategy,
    /// The key's fields (silver's columns) and source columns (bronze's).
    pub key: Vec<(&'a str, &'a str)>,
    /// An `upsert`'s changed field and its source column.
    pub changed: Option<(&'a str, &'a str)>,
    /// An `upsert`'s version column instead (`rowversion`, an increasing
    /// integer): read between two versions, as `cdc` is.
    pub version: Option<&'a str>,
    pub overlap_days: u32,
    pub reload: Option<ReloadEvery>,
}

/// An `incremental` load as a cut compiles it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Incremental<'a> {
    /// The mapped field (silver's column).
    pub field: &'a str,
    /// Its source column (bronze's).
    pub column: &'a str,
    /// The window's days.
    pub days: u32,
    pub overlap_days: u32,
    pub reload: Option<ReloadEvery>,
    pub corrections: Corrections,
}

impl ReadFrom {
    /// No load; a `snapshot` or `replace` one with nothing else; an
    /// `incremental` one on the window's field with an overlap of 0 to 31
    /// days; an `upsert` one on a field with an overlap of 0 to 31 days;
    /// a `cdc` one with no field nor overlap. Only `incremental` takes
    /// corrections, `snapshot` and `replace` no reload. The key and the
    /// field's type are the mapping's checks ([`Mapping::check`]).
    fn load_is_valid(&self) -> bool {
        let Some(load) = &self.load else {
            return true;
        };
        let no_corrections = load.corrections == Corrections::Reversal;
        match load.strategy {
            LoadStrategy::Snapshot | LoadStrategy::Replace => {
                load.field.is_none()
                    && load.version.is_none()
                    && load.overlap_days == 0
                    && load.reload.is_none()
                    && no_corrections
            }
            LoadStrategy::Upsert => {
                // A date field with its overlap, or a version with none.
                let by_date = load.field.is_some()
                    && load.version.is_none()
                    && load.overlap_days <= MAX_OVERLAP_DAYS;
                let by_version = load.field.is_none()
                    && load.version.as_ref().is_some_and(|v| !v.trim().is_empty())
                    && load.overlap_days == 0;
                (by_date || by_version) && no_corrections
            }
            LoadStrategy::Cdc => {
                load.field.is_none()
                    && load.version.is_none()
                    && load.overlap_days == 0
                    && no_corrections
            }
            LoadStrategy::Incremental => {
                load.overlap_days <= MAX_OVERLAP_DAYS
                    && load.version.is_none()
                    && self
                        .window
                        .as_ref()
                        .is_some_and(|w| load.field.as_ref().is_none_or(|f| *f == w.field))
            }
        }
    }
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
    /// A group: a field results are grouped by (office, advisor, channel).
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
    /// The client's advisor (decision 0098): a dimension field whose
    /// groups are advisor codes, the key of the advisors' dataset. One
    /// field, text, also a dimension.
    Advisor,
    /// On the advisors' dataset (decision 0098): the advisor's office. One
    /// field, text; the dataset's key is the advisor code.
    AdvisorOffice,
    /// On the advisors' dataset (decision 0098): the advisor's e-mail,
    /// which links a person to their advisor code. One field, text.
    AdvisorEmail,
    /// Who a record is, for whoever corrects it (the ruling of 2026-12-08
    /// on decision 0098): the kind of the holder's identity document. One
    /// field. Shown, with the other two, only in the advisors' records to
    /// correct, to those who read the advisor's rows.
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
            Self::Advisor => "advisor",
            Self::AdvisorOffice => "advisor_office",
            Self::AdvisorEmail => "advisor_email",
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
                | Self::Advisor
                | Self::AdvisorOffice
                | Self::AdvisorEmail
                | Self::DocumentType
                | Self::DocumentNumber
        )
    }

    /// The type its field must have, if one.
    fn kind(self) -> Option<Kind> {
        match self {
            Self::Updated => Some(Kind::Date),
            Self::OutlierAmount | Self::Drift => Some(Kind::Number),
            Self::Active | Self::Advisor | Self::AdvisorOffice | Self::AdvisorEmail => {
                Some(Kind::Text)
            }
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
    /// The `advisor` field without the `dimension` role (decision 0098).
    AdvisorDimension {
        field: String,
        at: Position,
    },
    /// An advisor's office or e-mail on a dataset whose key is not one
    /// field, the advisor code (decision 0098).
    AdvisorKey {
        field: String,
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
        self.check_roles()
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
            self.check_advisor(name, f)?;
        }
        Ok(())
    }

    /// The advisor is a dimension; the advisors' office and e-mail sit on
    /// a dataset keyed by the advisor code alone (decision 0098).
    fn check_advisor(&self, name: &str, f: &At<FieldMapping>) -> Result<(), MappingError> {
        let roles = &f.value.roles;
        let (field, at) = (name.to_string(), f.at);
        if roles.contains(&FieldRole::Advisor) && !roles.contains(&FieldRole::Dimension) {
            return Err(MappingError::AdvisorDimension { field, at });
        }
        let of_advisors = [FieldRole::AdvisorOffice, FieldRole::AdvisorEmail];
        if of_advisors.iter().any(|r| roles.contains(r)) && self.key.len() != 1 {
            return Err(MappingError::AdvisorKey { field, at });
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

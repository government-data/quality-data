//! Layers per bucket (decision 0114, amendment of 2026-12-22, later): a
//! dataset's layers (bronze, silver, the files' rejects and its gold rows)
//! live in the bucket it was mapped into, `qd-lake` or a data bucket marked
//! for layers, each bucket with its own Trino catalogs. Pure:
//!
//! - [`Catalogs::of`]: a bucket's three catalogs, named as engine-trino's
//!   rules name them (`lake_<s>`, `lake_maint_<s>`, `gold_<s>`, `s` the
//!   bucket with `-` → `_`);
//! - [`relocate`]: a statement compiled against `qd-lake`'s catalogs moved
//!   to the dataset's (and each reference's) bucket, outside quoted text;
//! - [`may_choose`]: whether a mapping may name a bucket.

use std::collections::BTreeMap;

/// The platform's own warehouse.
pub const PLATFORM: &str = "qd-lake";

/// A bucket's catalogs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Catalogs {
    /// Jobs' reads and writes (`lake`).
    pub lake: String,
    /// Prepare's and maintain's (`lake_maint`).
    pub maint: String,
    /// What people and Superset read (`gold`).
    pub gold: String,
}

impl Catalogs {
    /// `qd-lake`'s catalogs.
    pub fn platform() -> Self {
        Self {
            lake: "lake".into(),
            maint: "lake_maint".into(),
            gold: "gold".into(),
        }
    }

    /// The catalogs of `bucket` (`None` or `qd-lake`: the platform's);
    /// `None` for a bucket that cannot hold layers ([`may_hold_layers`]).
    pub fn of(bucket: Option<&str>) -> Option<Self> {
        match bucket {
            None | Some(PLATFORM) => Some(Self::platform()),
            Some(b) if may_hold_layers(b) => {
                let s = b.replace('-', "_");
                Some(Self {
                    lake: format!("lake_{s}"),
                    maint: format!("lake_maint_{s}"),
                    gold: format!("gold_{s}"),
                })
            }
            Some(_) => None,
        }
    }

    /// Whether these are `qd-lake`'s.
    pub fn is_platform(&self) -> bool {
        self.lake == "lake"
    }
}

/// A dataset's layer schemas (its bronze's and its silver's namespaces),
/// the same in whichever bucket's catalogs it lives.
pub fn layer_schemas(dataset: &str) -> [String; 2] {
    [format!("{dataset}_bronze"), format!("{dataset}_silver")]
}

/// Whether `bucket` may hold layers: a data bucket's name (`[a-z0-9-]`, 3
/// to 63, no `-` at either end), never the platform's own (`qd-…`), nor
/// `maint` / `maint-…`, whose catalogs would read as another bucket's
/// maintenance catalog.
pub fn may_hold_layers(bucket: &str) -> bool {
    let b = bucket.as_bytes();
    (3..=63).contains(&b.len())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
        && b[0] != b'-'
        && b[b.len() - 1] != b'-'
        && !bucket.starts_with("qd-")
        && bucket != "maint"
        && !bucket.starts_with("maint-")
}

/// Why a mapping may not name a bucket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BucketRefused {
    /// Not a bucket marked for layers (nor `qd-lake`).
    NotLayers,
    /// The dataset's layers are in another bucket already (ruling 3).
    Fixed,
    /// A files source over a data bucket maps only into that bucket
    /// (ruling 5).
    NotLocation,
}

impl BucketRefused {
    /// The refusal's code.
    pub fn code(self) -> &'static str {
        match self {
            Self::NotLayers => "bucket_not_layers",
            Self::Fixed => "bucket_fixed",
            Self::NotLocation => "bucket_not_location",
        }
    }
}

/// Whether a mapping may put its dataset's layers in `asked` (`None`:
/// `qd-lake`): `fixed` is the bucket the dataset already lives in, if it
/// was mapped before; `location` the data bucket its files source reads,
/// if any; `layers` the buckets marked for layers.
pub fn may_choose(
    asked: Option<&str>,
    fixed: Option<Option<&str>>,
    location: Option<&str>,
    layers: &[String],
) -> Result<(), BucketRefused> {
    let asked = asked.filter(|b| *b != PLATFORM);
    if let Some(was) = fixed {
        let was = was.filter(|b| *b != PLATFORM);
        if was != asked {
            return Err(BucketRefused::Fixed);
        }
        return Ok(());
    }
    if let Some(b) = asked {
        if !may_hold_layers(b) || !layers.iter().any(|l| l == b) {
            return Err(BucketRefused::NotLayers);
        }
    }
    if let Some(loc) = location {
        if asked != Some(loc) {
            return Err(BucketRefused::NotLocation);
        }
    }
    Ok(())
}

/// The shared schemas that stay in `qd-lake` whatever a dataset's bucket:
/// the evaluations' scratch, the findings key, the checked e-mail domains.
const SHARED: &[&str] = &["quality_scratch", "quality_secrets", "quality_ref"];

/// The dataset a layer schema belongs to (`<d>_bronze`, `<d>_silver`).
fn layer_dataset(schema: &str) -> Option<&str> {
    schema
        .strip_suffix("_bronze")
        .or_else(|| schema.strip_suffix("_silver"))
        .filter(|d| !d.is_empty())
}

/// Where a relocation puts names: the bundle's own dataset's catalogs,
/// and each other dataset's (a reference) by name; a dataset not named is
/// in `qd-lake`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placement {
    pub own: Catalogs,
    /// Every bucketed dataset's catalogs by name, the own one's included
    /// (its `<d>_bronze` and `<d>_silver` are found here).
    pub others: BTreeMap<String, Catalogs>,
}

impl Placement {
    fn catalogs_of(&self, dataset: &str) -> Option<&Catalogs> {
        self.others.get(dataset)
    }

    /// The new catalog of `"<catalog>"."<schema>"`, or `None` to leave it.
    fn moved(&self, catalog: &str, schema: &str) -> Option<String> {
        let pick = |c: &Catalogs| match catalog {
            "lake" => Some(c.lake.clone()),
            "lake_maint" => Some(c.maint.clone()),
            "gold" => Some(c.gold.clone()),
            _ => None,
        };
        if SHARED.contains(&schema) {
            return None;
        }
        if schema == "quality_gold" || schema == "information_schema" {
            return pick(&self.own);
        }
        let dataset = layer_dataset(schema)?;
        match self.catalogs_of(dataset) {
            Some(c) => pick(c),
            None => None,
        }
    }

    /// Whether nothing would move.
    pub fn is_identity(&self) -> bool {
        self.own.is_platform() && self.others.values().all(Catalogs::is_platform)
    }
}

/// `sql` with every `"lake"."<schema>"`, `"lake_maint"."<schema>"` and
/// `"gold"."<schema>"` outside a quoted literal moved to the catalog
/// [`Placement`] gives it: gold's schema and `information_schema` to the
/// own dataset's bucket, a `<d>_bronze` / `<d>_silver` to `d`'s bucket,
/// the shared schemas left in `qd-lake`. Text inside `'…'` (rule literals)
/// is never touched.
pub fn relocate(sql: &str, place: &Placement) -> String {
    if place.is_identity() {
        return sql.to_string();
    }
    let b = sql.as_bytes();
    let mut out = String::with_capacity(sql.len() + 32);
    let mut i = 0;
    let mut copied = 0;
    while i < b.len() {
        match b[i] {
            b'\'' => {
                // A literal: up to its closing quote (`''` stays inside).
                i += 1;
                while i < b.len() {
                    if b[i] == b'\'' {
                        if b.get(i + 1) == Some(&b'\'') {
                            i += 2;
                            continue;
                        }
                        break;
                    }
                    i += 1;
                }
                i += 1;
            }
            b'"' => {
                let Some((catalog, after_catalog)) = quoted_at(sql, i) else {
                    i += 1;
                    continue;
                };
                let schema = (b.get(after_catalog) == Some(&b'.'))
                    .then(|| quoted_at(sql, after_catalog + 1))
                    .flatten();
                if let Some(new) = schema.and_then(|(s, _)| place.moved(catalog, s)) {
                    out.push_str(&sql[copied..i]);
                    out.push('"');
                    out.push_str(&new);
                    out.push('"');
                    copied = after_catalog;
                }
                i = after_catalog;
            }
            _ => i += 1,
        }
    }
    out.push_str(&sql[copied..]);
    out
}

/// A compiled bundle moved to its datasets' buckets: each statement
/// [`relocate`]d, a gold write's lock named after its table's new catalog.
pub fn relocate_bundle(bundle: &mut crate::bundle::Bundle, place: &Placement) {
    if place.is_identity() {
        return;
    }
    for s in &mut bundle.statements {
        let moved = relocate(&s.sql, place);
        if moved == s.sql {
            continue;
        }
        s.sql = moved;
        // A gold write's lock names its table's new catalog; any other
        // lock (an optimize's, the shared tables') stays as compiled.
        if s.lock.is_some() {
            if let Some(lock) = crate::bundle::gold_lock(&s.sql) {
                s.lock = Some(lock);
            }
        }
    }
}

/// The quoted identifier starting at `at` (`"name"`, `""` inside taken as
/// part of it) and the index right after its closing quote.
fn quoted_at(sql: &str, at: usize) -> Option<(&str, usize)> {
    let b = sql.as_bytes();
    if b.get(at) != Some(&b'"') {
        return None;
    }
    let mut i = at + 1;
    while i < b.len() {
        if b[i] == b'"' {
            if b.get(i + 1) == Some(&b'"') {
                i += 2;
                continue;
            }
            return Some((&sql[at + 1..i], i + 1));
        }
        i += 1;
    }
    None
}

/// The dataset a job user's grants are for (`job_<kind>_<dataset>`), if
/// the user is one dataset's; `None` for people, console and lookup runs,
/// sources, the catalog user and gold's maintenance (`job_maint_gold`).
fn dataset_of_subject(subject: &str) -> Option<&str> {
    if subject == "job_maint_gold" {
        return None;
    }
    let rest = subject.strip_prefix("job_")?;
    let (kind, name) = rest.split_once('_')?;
    matches!(
        kind,
        "rules" | "report" | "extract" | "sample" | "maint" | "domains" | "directory"
    )
    .then_some(name)
}

/// Grants placed in their datasets' buckets: a dataset's layer schema
/// (`<d>_bronze`, `<d>_silver`) in its bucket's catalog (people's `gold`,
/// a maintenance user's `lake_maint`, others' `lake`); gold's schema of a
/// dataset's own user in its bucket; gold's schema of a user not tied to
/// one dataset (people, console runs, gold's maintenance) kept and given
/// again, the same, on every bucket in `buckets` (the union views read
/// them all). Grants already naming a catalog are left. `buckets`'
/// catalogs are the layers buckets gold is installed in.
pub fn place_grants(
    grants: Vec<crate::job_grants::Grant>,
    datasets: &BTreeMap<String, Catalogs>,
    buckets: &[Catalogs],
) -> Vec<crate::job_grants::Grant> {
    let mut out = Vec::with_capacity(grants.len());
    for mut g in grants {
        if g.namespace.contains('.') {
            out.push(g);
            continue;
        }
        let person = g.subject.starts_with("person-");
        let maint = g.subject.starts_with("job_maint_");
        let pick = |c: &Catalogs| {
            if person {
                c.gold.clone()
            } else if maint {
                c.maint.clone()
            } else {
                c.lake.clone()
            }
        };
        if let Some(c) = layer_dataset(&g.namespace).and_then(|d| datasets.get(d)) {
            if !c.is_platform() {
                g.namespace = format!("{}.{}", pick(c), g.namespace);
            }
            out.push(g);
            continue;
        }
        if g.namespace != "quality_gold" {
            out.push(g);
            continue;
        }
        match dataset_of_subject(&g.subject) {
            Some(d) => {
                if let Some(c) = datasets.get(d).filter(|c| !c.is_platform()) {
                    // A dataset's gold is in its bucket; its users' gold
                    // grants are `lake`'s (people read through `gold`).
                    g.namespace = format!("{}.quality_gold", c.lake);
                }
                out.push(g);
            }
            None => {
                let copies: Vec<_> = buckets
                    .iter()
                    .filter(|c| !c.is_platform())
                    .map(|c| {
                        let mut copy = g.clone();
                        copy.namespace = format!("{}.quality_gold", pick(c));
                        copy
                    })
                    .collect();
                out.push(g);
                out.extend(copies);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(own: Option<&str>, others: &[(&str, &str)]) -> Placement {
        Placement {
            own: Catalogs::of(own).unwrap(),
            others: others
                .iter()
                .map(|(d, b)| (d.to_string(), Catalogs::of(Some(b)).unwrap()))
                .collect(),
        }
    }

    #[test]
    fn a_bucket_s_catalogs_and_the_platform_s() {
        assert_eq!(Catalogs::of(None).unwrap(), Catalogs::platform());
        assert_eq!(Catalogs::of(Some("qd-lake")).unwrap(), Catalogs::platform());
        let c = Catalogs::of(Some("datos-a")).unwrap();
        assert_eq!(
            (c.lake.as_str(), c.maint.as_str(), c.gold.as_str()),
            ("lake_datos_a", "lake_maint_datos_a", "gold_datos_a")
        );
        for b in [
            "qd-store-x",
            "maint",
            "maint-x",
            "-ab",
            "ab",
            "Datos",
            "a_b",
        ] {
            assert!(Catalogs::of(Some(b)).is_none(), "{b}");
        }
    }

    #[test]
    fn own_gold_own_layers_and_each_reference_in_its_bucket() {
        let p = place(
            Some("datos-b"),
            &[("clientes", "datos-b"), ("asesores", "datos-a")],
        );
        let sql = "INSERT INTO \"lake\".\"quality_gold\".\"findings\" SELECT * FROM \
                   \"lake\".\"clientes_silver\".\"t\" c JOIN \"lake\".\"asesores_silver\".\"a\" a \
                   ON c.x = a.x JOIN \"lake\".\"otros_silver\".\"o\" o ON true \
                   JOIN \"lake\".\"quality_secrets\".\"findings_key\" k ON true \
                   WHERE c.y = '\"lake\".\"quality_gold\".' AND \"lake\" = 1";
        let out = relocate(sql, &p);
        assert_eq!(
            out,
            "INSERT INTO \"lake_datos_b\".\"quality_gold\".\"findings\" SELECT * FROM \
             \"lake_datos_b\".\"clientes_silver\".\"t\" c JOIN \"lake_datos_a\".\"asesores_silver\".\"a\" a \
             ON c.x = a.x JOIN \"lake\".\"otros_silver\".\"o\" o ON true \
             JOIN \"lake\".\"quality_secrets\".\"findings_key\" k ON true \
             WHERE c.y = '\"lake\".\"quality_gold\".' AND \"lake\" = 1"
        );
        let maint = relocate(
            "ALTER TABLE \"lake_maint\".\"clientes_bronze\".\"t\" ADD COLUMN x",
            &p,
        );
        assert!(maint.starts_with("ALTER TABLE \"lake_maint_datos_b\".\"clientes_bronze\""));
        let view = relocate(
            "SELECT * FROM \"gold\".\"quality_gold\".\"current_run\"",
            &p,
        );
        assert_eq!(
            view,
            "SELECT * FROM \"gold_datos_b\".\"quality_gold\".\"current_run\""
        );
    }

    #[test]
    fn may_choose_follows_the_rulings() {
        let layers = vec!["datos-a".to_string()];
        assert_eq!(may_choose(None, None, None, &layers), Ok(()));
        assert_eq!(may_choose(Some("datos-a"), None, None, &layers), Ok(()));
        assert_eq!(
            may_choose(Some("datos-z"), None, None, &layers),
            Err(BucketRefused::NotLayers)
        );
        assert_eq!(
            may_choose(Some("datos-a"), Some(None), None, &layers),
            Err(BucketRefused::Fixed)
        );
        assert_eq!(
            may_choose(Some("qd-lake"), Some(Some("qd-lake")), None, &layers),
            Ok(())
        );
        assert_eq!(
            may_choose(None, None, Some("datos-a"), &layers),
            Err(BucketRefused::NotLocation)
        );
        assert_eq!(
            may_choose(Some("datos-a"), None, Some("datos-a"), &layers),
            Ok(())
        );
    }
}

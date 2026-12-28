//! A dataset's mapping read from YAML (decision 0020). Synthetic names.

use quality::mapping::{Kind, Mapping, MappingError, Semantic};
use quality_rules::check::FieldType;

const MAPPING: &str = "dataset: clientes
source: fuente_clientes
key: [Documento]
fields:
  Documento: { column: Nit, type: text, semantic: document }
  ActividadLaboral: { column: ActLaboral, type: text }
  FechaNacimiento: { column: FecNacimiento, type: date }
  Correo: { column: Email, type: text, semantic: email }
  Ingresos: { column: TotIngresos, type: number, semantic: amount }
";

#[test]
fn reads_a_mapping_and_gives_the_rules_their_schema() {
    let m = Mapping::parse(MAPPING).unwrap();
    assert_eq!(
        (m.dataset.value.as_str(), m.source.value.as_str()),
        ("clientes", "fuente_clientes")
    );
    assert_eq!(m.fields["ActividadLaboral"].value.column, "ActLaboral");
    assert_eq!(m.fields["Correo"].value.semantic, Some(Semantic::Email));
    assert_eq!(m.fields["Ingresos"].value.kind, Kind::Number);
    let schema = m.schema();
    assert_eq!(schema.fields["Correo"], FieldType::Email);
    assert_eq!(schema.fields["Documento"], FieldType::Text);
    assert_eq!(schema.fields["FechaNacimiento"], FieldType::Date);
}

#[test]
fn refuses_what_does_not_hold_together() {
    let key = MAPPING.replace("key: [Documento]", "key: [Doc]");
    assert_eq!(
        Mapping::parse(&key),
        Err(MappingError::UnknownKey {
            field: "Doc".into()
        })
    );
    let same = MAPPING.replace("column: Email", "column: Nit");
    assert!(
        matches!(Mapping::parse(&same), Err(MappingError::SameColumn { column, .. }) if column == "Nit")
    );
    // Trino lowercases names: `NIT` and `Nit` are one column.
    let same = MAPPING.replace("column: Email", "column: NIT");
    assert!(matches!(
        Mapping::parse(&same),
        Err(MappingError::SameColumn { .. })
    ));
    assert!(quality::mapping::same_name(
        "FechaNacimiento",
        "fechanacimiento"
    ));
    assert!(quality::mapping::same_name("AÑO", "año"));
    assert!(!quality::mapping::same_name("Nit", "nit2"));
    let kind = MAPPING.replace("type: date", "type: fecha");
    assert!(
        matches!(Mapping::parse(&kind), Err(MappingError::Parse(p)) if p.at.map(|a| a.line) == Some(7))
    );
    let unknown = MAPPING.replace("type: number,", "type: number, cde: true,");
    assert!(matches!(
        Mapping::parse(&unknown),
        Err(MappingError::Parse(_))
    ));
}

#[test]
fn documents_the_dataset_and_each_field() {
    let yaml = MAPPING
        .replace(
            "dataset: clientes\n",
            "dataset: clientes\ndescription: Clientes personas naturales\n",
        )
        .replace(
            "column: ActLaboral, type: text }",
            "column: ActLaboral, type: text, description: Actividad laboral declarada }",
        );
    let m = Mapping::parse(&yaml).unwrap();
    assert_eq!(
        m.description.as_deref(),
        Some("Clientes personas naturales")
    );
    assert_eq!(
        m.fields["ActividadLaboral"].value.description.as_deref(),
        Some("Actividad laboral declarada")
    );
}

#[test]
fn names_the_source_and_table_an_extraction_reads() {
    let yaml = MAPPING.replace(
        "source: fuente_clientes\n",
        "source: fuente_clientes\nfrom: { source: core, table: dbo.clientes }\n",
    );
    let from = Mapping::parse(&yaml).unwrap().from.unwrap().value;
    assert_eq!(
        (from.source.as_str(), from.table.as_str()),
        ("core", "dbo.clientes")
    );
    assert!(Mapping::parse(MAPPING).unwrap().from.is_none(), "optional");
    for bad in [
        "{ source: Core, table: clientes }",
        "{ source: core, table: \"clientes; drop\" }",
        "{ source: core, table: a.b.c.d }",
        "{ source: core, table: dbo. }",
    ] {
        let yaml = MAPPING.replace(
            "source: fuente_clientes\n",
            &format!("source: fuente_clientes\nfrom: {bad}\n"),
        );
        assert!(
            matches!(Mapping::parse(&yaml), Err(MappingError::ReadFrom { at }) if at.line == 3),
            "{bad}"
        );
    }
}

/// Decision 0108: a full name `database.schema.table` names the database of
/// the source's server whose listing has its schema and table; a shorter
/// name reads the source's own database.
#[test]
fn a_full_name_gives_the_database_it_reads() {
    let from = |table: &str| quality::mapping::ReadFrom {
        source: "sqlserver_transaccional".into(),
        table: table.into(),
        window: None,
        load: None,
    };
    let full = from("DMTransaccional.dbo.DetalladoOperaciones");
    assert_eq!(
        full.schema_and_table(),
        (Some("dbo"), "DetalladoOperaciones")
    );
    assert_eq!(full.database(), Some("DMTransaccional"));
    let short = from("dbo.DetalladoOperaciones");
    assert_eq!(
        short.schema_and_table(),
        (Some("dbo"), "DetalladoOperaciones")
    );
    assert_eq!(short.database(), None);
    assert_eq!(from("clientes").schema_and_table(), (None, "clientes"));
}

/// Decision 0100: a window names a mapped date field and 1 to 3660 days;
/// its filter reads the field's source column.
#[test]
fn a_window_reads_a_mapped_date_over_one_to_3660_days() {
    let with = |window: &str| {
        MAPPING.replace(
            "source: fuente_clientes\n",
            &format!("source: fuente_clientes\nfrom: {{ source: core, table: dbo.clientes, window: {window} }}\n"),
        )
    };
    let m = Mapping::parse(&with("{ field: FechaNacimiento, days: 365 }")).unwrap();
    assert_eq!(m.window_column(), Some(("FecNacimiento", 365)));
    assert_eq!(Mapping::parse(MAPPING).unwrap().window_column(), None);
    for days in [1, 3660] {
        let ok = with(&format!("{{ field: FechaNacimiento, days: {days} }}"));
        assert!(Mapping::parse(&ok).is_ok(), "{days}");
    }
    for bad in [
        "{ field: FechaNacimiento, days: 0 }",
        "{ field: FechaNacimiento, days: 3661 }",
        "{ field: Ingresos, days: 365 }",
        "{ field: FecNacimiento, days: 365 }",
    ] {
        assert!(
            matches!(Mapping::parse(&with(bad)), Err(MappingError::Window { at }) if at.line == 3),
            "{bad}"
        );
    }
    let unknown = with("{ field: FechaNacimiento, days: 365, from: now }");
    assert!(matches!(
        Mapping::parse(&unknown),
        Err(MappingError::Parse(_))
    ));
}

/// The schema editors use for mapping files: regenerate it with
/// `UPDATE_SCHEMA=1 cargo test -p quality`.
#[test]
fn the_published_mapping_schema_is_current() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/mapping.schema.json");
    let current = serde_json::to_string_pretty(&Mapping::json_schema()).unwrap() + "\n";
    if std::env::var_os("UPDATE_SCHEMA").is_some() {
        std::fs::write(path, &current).unwrap();
    }
    let published = std::fs::read_to_string(path).unwrap_or_default();
    assert!(
        published == current,
        "mapping.schema.json is stale: UPDATE_SCHEMA=1 cargo test -p quality"
    );
}

#[test]
fn a_fields_roles_hold_together() {
    use quality::mapping::FieldRole;
    let roles = MAPPING
        .replace(
            "semantic: document }",
            "semantic: document, roles: [entity] }",
        )
        .replace(
            "ActividadLaboral: { column: ActLaboral, type: text }",
            "ActividadLaboral: { column: ActLaboral, type: text, roles: [dimension, segment] }",
        )
        .replace(
            "semantic: amount }",
            "semantic: amount, roles: [outlier_amount, drift] }",
        );
    let m = Mapping::parse(&roles).unwrap();
    assert_eq!(
        m.roles()
            .into_iter()
            .map(FieldRole::name)
            .collect::<Vec<_>>(),
        ["entity", "dimension", "segment", "outlier_amount", "drift"]
    );
    assert!(Mapping::parse(MAPPING).unwrap().roles().is_empty());

    // One segment; an updated date is a date, a drift variable a number.
    let two = roles.replace(
        "Documento: { column: Nit, type: text, semantic: document, roles: [entity] }",
        "Documento: { column: Nit, type: text, semantic: document, roles: [segment] }",
    );
    assert!(matches!(
        Mapping::parse(&two),
        Err(MappingError::OneField { role: FieldRole::Segment, field, .. }) if field == "Documento"
    ));
    for (field, role) in [
        (
            "Correo: { column: Email, type: text, semantic: email",
            "updated",
        ),
        (
            "FechaNacimiento: { column: FecNacimiento, type: date",
            "drift",
        ),
    ] {
        let wrong = roles.replace(
            &format!("{field} }}"),
            &format!("{field}, roles: [{role}] }}"),
        );
        assert!(
            matches!(Mapping::parse(&wrong), Err(MappingError::RoleType { .. })),
            "{role}"
        );
    }
    let unknown = roles.replace("roles: [entity]", "roles: [group]");
    assert!(matches!(
        Mapping::parse(&unknown),
        Err(MappingError::Parse(_))
    ));
}

#[test]
fn a_field_weighs_by_its_priority_and_may_expire() {
    use quality::mapping::Priority;
    let yaml = MAPPING.replace(
        "semantic: email }",
        "semantic: email, priority: critical, expires: true }",
    );
    let m = Mapping::parse(&yaml).unwrap();
    let correo = &m.fields["Correo"].value;
    assert_eq!(
        (correo.priority, correo.expires),
        (Priority::Critical, true)
    );
    assert_eq!(correo.priority.weight(), 4);
    let documento = &m.fields["Documento"].value;
    assert_eq!(
        (documento.priority, documento.expires),
        (Priority::Medium, false)
    );
    assert_eq!(Priority::Low.weight(), 1);
    let unknown = MAPPING.replace("semantic: email }", "semantic: email, priority: urgent }");
    assert!(matches!(
        Mapping::parse(&unknown),
        Err(MappingError::Parse(_))
    ));
}

#[test]
fn the_active_field_lists_its_active_values() {
    use quality::mapping::FieldRole;
    let active = MAPPING.replace(
        "ActividadLaboral: { column: ActLaboral, type: text }",
        "ActividadLaboral: { column: ActLaboral, type: text, roles: [active], active_values: [A, Activo] }",
    );
    let m = Mapping::parse(&active).unwrap();
    assert!(m.roles().contains(&FieldRole::Active));
    assert_eq!(FieldRole::Active.name(), "active");
    assert_eq!(
        m.fields["ActividadLaboral"].value.active_values,
        ["A", "Activo"]
    );
    assert!(m.fields["Correo"].value.active_values.is_empty());

    let refused = |yaml: &str| matches!(Mapping::parse(yaml), Err(MappingError::ActiveValues { field, .. }) if field == "ActividadLaboral");
    // The role needs its values, none blank; the values need the role.
    assert!(refused(&active.replace(", active_values: [A, Activo]", "")));
    assert!(refused(&active.replace("[A, Activo]", "[A, ' ']")));
    assert!(refused(&active.replace("roles: [active], ", "")));
    // One field, text.
    let two = active.replace(
        "semantic: email }",
        "semantic: email, roles: [active], active_values: [S] }",
    );
    assert!(matches!(
        Mapping::parse(&two),
        Err(MappingError::OneField {
            role: FieldRole::Active,
            ..
        })
    ));
    let date = MAPPING.replace(
        "FechaNacimiento: { column: FecNacimiento, type: date }",
        "FechaNacimiento: { column: FecNacimiento, type: date, roles: [active], active_values: [A] }",
    );
    assert!(matches!(
        Mapping::parse(&date),
        Err(MappingError::RoleType {
            role: FieldRole::Active,
            ..
        })
    ));
}

#[test]
fn the_owner_is_one_text_dimension_and_its_group_sits_on_the_owners_key() {
    use quality::mapping::FieldRole;
    let owner = MAPPING.replace(
        "ActividadLaboral: { column: ActLaboral, type: text }",
        "ActividadLaboral: { column: ActLaboral, type: text, roles: [dimension, owner] }",
    );
    let m = Mapping::parse(&owner).unwrap();
    assert!(m.roles().contains(&FieldRole::Owner));
    assert_eq!(FieldRole::Owner.name(), "owner");
    // A dimension too.
    let alone = owner.replace("[dimension, owner]", "[owner]");
    assert!(
        matches!(Mapping::parse(&alone), Err(MappingError::OwnerDimension { field, .. }) if field == "ActividadLaboral")
    );
    // One field, text.
    let two = owner.replace(
        "semantic: email }",
        "semantic: email, roles: [dimension, owner] }",
    );
    assert!(matches!(
        Mapping::parse(&two),
        Err(MappingError::OneField {
            role: FieldRole::Owner,
            ..
        })
    ));
    let number = MAPPING.replace(
        "semantic: amount }",
        "semantic: amount, roles: [dimension, owner] }",
    );
    assert!(matches!(
        Mapping::parse(&number),
        Err(MappingError::RoleType {
            role: FieldRole::Owner,
            ..
        })
    ));
    // The owners' group and e-mail: on a dataset keyed by one field.
    let group = MAPPING.replace(
        "ActividadLaboral: { column: ActLaboral, type: text }",
        "ActividadLaboral: { column: ActLaboral, type: text, roles: [owner_group] }",
    );
    let o = Mapping::parse(&group).unwrap();
    assert!(o.roles().contains(&FieldRole::OwnerGroup));
    let mail = MAPPING.replace(
        "semantic: email }",
        "semantic: email, roles: [owner_email] }",
    );
    assert!(Mapping::parse(&mail).is_ok());
    let two_keys = group.replace("key: [Documento]", "key: [Documento, Correo]");
    assert!(
        matches!(Mapping::parse(&two_keys), Err(MappingError::OwnerKey { field, .. }) if field == "ActividadLaboral")
    );
}

/// Decision 0109: an `incremental` load advances by its window's field,
/// re-reading 0 to 31 days; `snapshot` takes no other option; no load is
/// a snapshot.
#[test]
fn an_incremental_load_advances_by_its_windows_field() {
    let with = |rest: &str| {
        MAPPING.replace(
            "source: fuente_clientes\n",
            &format!(
                "source: fuente_clientes\nfrom: {{ source: core, table: dbo.clientes{rest} }}\n"
            ),
        )
    };
    let window = ", window: { field: FechaNacimiento, days: 365 }";
    let m = Mapping::parse(&with(&format!(
        "{window}, load: {{ strategy: incremental, overlap_days: 3, reload: {{ every: monthly }} }}"
    )))
    .unwrap();
    let inc = m.incremental().unwrap();
    assert_eq!(
        (inc.field, inc.column, inc.days, inc.overlap_days),
        ("FechaNacimiento", "FecNacimiento", 365, 3)
    );
    assert_eq!(inc.reload, Some(quality::mapping::ReloadEvery::Monthly));
    for ok in [
        format!("{window}, load: {{ strategy: incremental, field: FechaNacimiento, corrections: reversal }}"),
        format!("{window}, load: {{ strategy: snapshot }}"),
        window.to_string(),
    ] {
        let m = Mapping::parse(&with(&ok)).unwrap_or_else(|e| panic!("{ok}: {e:?}"));
        assert_eq!(m.incremental().is_some(), ok.contains("incremental"), "{ok}");
    }
    // With no window, nothing else: a files source's (every new file whole).
    let bare = Mapping::parse(&with(", load: { strategy: incremental }")).unwrap();
    assert!(bare.incremental().is_none());
    assert_eq!(bare.strategy(), quality::mapping::LoadStrategy::Incremental);
    for bad in [
        ", load: { strategy: incremental, overlap_days: 3 }".to_string(),
        ", load: { strategy: incremental, field: FechaNacimiento }".to_string(),
        ", load: { strategy: incremental, corrections: fingerprint }".to_string(),
        format!("{window}, load: {{ strategy: incremental, field: Ingresos }}"),
        format!("{window}, load: {{ strategy: incremental, overlap_days: 32 }}"),
        format!("{window}, load: {{ strategy: snapshot, overlap_days: 3 }}"),
    ] {
        assert!(
            matches!(Mapping::parse(&with(&bad)), Err(MappingError::Load { at }) if at.line == 3),
            "{bad}"
        );
    }
}

/// Decision 0109: `replace` takes no option; `upsert` reads by the key
/// after a mapped date field; `cdc` by the key, with no field; only
/// `incremental` takes corrections.
#[test]
fn a_keyed_load_needs_the_key_and_upsert_a_date_field() {
    use quality::mapping::LoadStrategy;
    let with = |rest: &str| {
        MAPPING.replace(
            "source: fuente_clientes\n",
            &format!(
                "source: fuente_clientes\nfrom: {{ source: core, table: dbo.clientes{rest} }}\n"
            ),
        )
    };
    let m = Mapping::parse(&with(
        ", load: { strategy: upsert, field: FechaNacimiento, overlap_days: 2, reload: { every: weekly } }",
    ))
    .unwrap();
    let k = m.keyed().unwrap();
    assert_eq!(k.strategy, LoadStrategy::Upsert);
    assert_eq!(k.key, [("Documento", "Nit")]);
    assert_eq!(k.changed, Some(("FechaNacimiento", "FecNacimiento")));
    assert_eq!(
        (k.overlap_days, k.reload),
        (2, Some(quality::mapping::ReloadEvery::Weekly))
    );
    let v = Mapping::parse(&with(", load: { strategy: upsert, version: RowVer }")).unwrap();
    let kv = v.keyed().unwrap();
    assert_eq!((kv.changed, kv.version), (None, Some("RowVer")));
    let c = Mapping::parse(&with(", load: { strategy: cdc }")).unwrap();
    assert_eq!(
        c.keyed().map(|k| (k.strategy, k.changed)),
        Some((LoadStrategy::Cdc, None))
    );
    let r = Mapping::parse(&with(", load: { strategy: replace }")).unwrap();
    assert_eq!((r.strategy(), r.keyed()), (LoadStrategy::Replace, None));
    assert_eq!(
        Mapping::parse(MAPPING).unwrap().strategy(),
        LoadStrategy::Snapshot
    );
    for bad in [
        ", load: { strategy: replace, reload: { every: monthly } }",
        ", load: { strategy: upsert }",
        ", load: { strategy: upsert, field: Ingresos }",
        ", load: { strategy: upsert, field: FechaNacimiento, corrections: fingerprint }",
        ", load: { strategy: cdc, field: FechaNacimiento }",
        ", load: { strategy: cdc, overlap_days: 1 }",
        ", load: { strategy: snapshot, corrections: fingerprint }",
        ", load: { strategy: upsert, field: FechaNacimiento, version: RowVer }",
        ", load: { strategy: upsert, version: RowVer, overlap_days: 2 }",
        ", load: { strategy: cdc, version: RowVer }",
        ", load: { strategy: replace, version: RowVer }",
    ] {
        assert!(
            matches!(Mapping::parse(&with(bad)), Err(MappingError::Load { .. })),
            "{bad}"
        );
    }
    let keyless = with(", load: { strategy: cdc }").replace("key: [Documento]\n", "");
    assert!(matches!(
        Mapping::parse(&keyless),
        Err(MappingError::Load { .. })
    ));
}

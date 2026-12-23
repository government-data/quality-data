//! Layers per bucket (decision 0114, amendment of 2026-12-22): a compiled
//! statement moved to its datasets' buckets changes only catalog names
//! outside quoted text, the same way twice, and leaves no neutral catalog
//! (core decision 0112's amendment of 2026-12-23: no bucket without a
//! name, `qd-lake`'s catalogs included).

use proptest::prelude::*;
use quality::layers_bucket::{relocate, Catalogs, Placement};

fn token() -> impl Strategy<Value = String> {
    prop_oneof![
        Just("\"lake\".\"quality_gold\".\"findings\"".to_string()),
        Just("\"lake\".\"ds_silver\".\"t\"".to_string()),
        Just("\"lake\".\"ref_bronze\".\"t$refs\"".to_string()),
        Just("\"lake_maint\".\"ds_bronze\".\"t\"".to_string()),
        Just("\"gold\".\"quality_gold\".\"v_x\"".to_string()),
        Just("\"lake\".\"quality_scratch\".\"record_icd\"".to_string()),
        Just("\"lake\".\"information_schema\".\"columns\"".to_string()),
        Just("\"lake\".\"other_silver\".\"t\"".to_string()),
        Just("\"lake\"".to_string()),
        Just("\"a\"\"b\"".to_string()),
        "'[a-z\" .]{0,12}'"
            .prop_map(|s| s.replace('\'', "''"))
            .prop_map(|s| format!("'{s}'")),
        "[a-z ,=()0-9]{0,8}",
    ]
}

fn sql() -> impl Strategy<Value = String> {
    prop::collection::vec(token(), 0..12).prop_map(|t| t.join(" "))
}

/// Whether a neutral catalog (`"lake"`, `"lake_maint"`, `"gold"`) heads a
/// name outside quoted text.
fn has_neutral(s: &str) -> bool {
    let mut in_literal = false;
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\'' {
            in_literal = !in_literal;
        } else if !in_literal && b[i] == b'"' {
            for n in ["\"lake\".\"", "\"lake_maint\".\"", "\"gold\".\""] {
                if s[i..].starts_with(n) {
                    return true;
                }
            }
        }
        i += 1;
    }
    false
}

fn placement() -> Placement {
    Placement {
        own: Catalogs::of(Some("datos-b")).unwrap(),
        others: [
            ("ds".to_string(), Catalogs::of(Some("datos-b")).unwrap()),
            ("ref".to_string(), Catalogs::of(Some("datos-a")).unwrap()),
        ]
        .into(),
    }
}

/// The text inside single quotes, in order.
fn literals(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut inside = None;
    let b: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < b.len() {
        if b[i] == '\'' {
            match inside.take() {
                None => inside = Some(String::new()),
                Some(cur) => {
                    if b.get(i + 1) == Some(&'\'') {
                        let mut cur = cur;
                        cur.push('\'');
                        inside = Some(cur);
                        i += 2;
                        continue;
                    }
                    out.push(cur);
                }
            }
        } else if let Some(cur) = inside.as_mut() {
            cur.push(b[i]);
        }
        i += 1;
    }
    out
}

proptest! {
    #[test]
    fn literals_never_change_and_twice_is_once(s in sql()) {
        let p = placement();
        let once = relocate(&s, &p);
        prop_assert_eq!(literals(&once), literals(&s));
        prop_assert_eq!(relocate(&once, &p), once.clone());
        // Only catalog names changed: dropping the buckets' names gives back the text.
        let back = once
            .replace("\"lake_maint_datos_b\"", "\"lake_maint\"")
            .replace("\"lake_datos_b\"", "\"lake\"")
            .replace("\"lake_datos_a\"", "\"lake\"")
            .replace("\"gold_datos_b\"", "\"gold\"")
            .replace("\"lake_qd_lake\"", "\"lake\"");
        prop_assert_eq!(back, s.clone());
        prop_assert!(!has_neutral(&once), "{}", once);
        prop_assert!(!once.contains("\"lake\".\"ds_silver\""));
        prop_assert!(!once.contains("\"lake\".\"quality_gold\""));
    }

    #[test]
    fn the_platform_s_placement_names_qd_lake_s_catalogs(s in sql()) {
        let p = Placement { own: Catalogs::platform(), others: Default::default() };
        let once = relocate(&s, &p);
        prop_assert!(!has_neutral(&once), "{}", once);
        let back = once
            .replace("\"lake_maint_qd_lake\"", "\"lake_maint\"")
            .replace("\"lake_qd_lake\"", "\"lake\"")
            .replace("\"gold_qd_lake\"", "\"gold\"");
        prop_assert_eq!(back, s);
    }
}

mod grants {
    use quality::job_grants::{Grant, Privilege, Rows};
    use quality::layers_bucket::{place_grants, Catalogs};

    fn g(subject: &str, ns: &str, rows: Option<&[&str]>) -> Grant {
        Grant {
            subject: subject.into(),
            namespace: ns.into(),
            tables: vec!["*".into()],
            privileges: vec![Privilege::Select],
            rows: rows.map(|r| Rows {
                column: "dataset".into(),
                values: r.iter().map(|v| v.to_string()).collect(),
            }),
            masked: Vec::new(),
        }
    }

    #[test]
    fn each_grant_lands_in_its_dataset_s_bucket() {
        let a = Catalogs::of(Some("datos-a")).unwrap();
        let b = Catalogs::of(Some("datos-b")).unwrap();
        let datasets = [
            ("asesores".to_string(), a.clone()),
            ("clientes".to_string(), b.clone()),
        ]
        .into();
        let person = "person-00000000-0000-4000-8000-00000000000a";
        let placed = place_grants(
            vec![
                g("job_rules_clientes", "clientes_silver", None),
                g("job_rules_clientes", "asesores_silver", None),
                g("job_maint_clientes", "clientes_bronze", None),
                g("job_rules_clientes", "quality_gold", Some(&["clientes"])),
                g("job_rules_ventas", "ventas_silver", None),
                g("job_rules_ventas", "quality_gold", Some(&["ventas"])),
                g(person, "quality_gold", Some(&["clientes", "ventas"])),
                g(person, "asesores_silver", None),
                g("job_maint_gold", "quality_gold", None),
                g("job_source_crm", "src_crm.*", None),
                g("job_rules_clientes", "quality_scratch", Some(&["clientes"])),
            ],
            &datasets,
            &[a, b],
        );
        let ns: Vec<(&str, &str)> = placed
            .iter()
            .map(|g| (g.subject.as_str(), g.namespace.as_str()))
            .collect();
        assert_eq!(
            ns,
            vec![
                ("job_rules_clientes", "lake_datos_b.clientes_silver"),
                ("job_rules_clientes", "lake_datos_a.asesores_silver"),
                ("job_maint_clientes", "lake_maint_datos_b.clientes_bronze"),
                ("job_rules_clientes", "lake_datos_b.quality_gold"),
                ("job_rules_ventas", "lake_qd_lake.ventas_silver"),
                ("job_rules_ventas", "lake_qd_lake.quality_gold"),
                (person, "gold_qd_lake.quality_gold"),
                (person, "gold_datos_a.quality_gold"),
                (person, "gold_datos_b.quality_gold"),
                (person, "gold_datos_a.asesores_silver"),
                ("job_maint_gold", "lake_maint_qd_lake.quality_gold"),
                ("job_maint_gold", "lake_maint_datos_a.quality_gold"),
                ("job_maint_gold", "lake_maint_datos_b.quality_gold"),
                ("job_source_crm", "src_crm.*"),
                ("job_rules_clientes", "lake_qd_lake.quality_scratch"),
            ]
        );
        assert!(
            placed.iter().all(|g| g.namespace.contains('.')),
            "every grant named"
        );
        // A person's copies carry the same rows: no dataset more.
        let rows: Vec<_> = placed
            .iter()
            .filter(|g| g.subject == person && g.namespace.ends_with("quality_gold"))
            .map(|g| g.rows.clone())
            .collect();
        assert!(rows.windows(2).all(|w| w[0] == w[1]));
    }
}

mod runs {
    use quality::job_grants::{Grant, Privilege};
    use quality::layers_bucket::{place_grants, Catalogs};

    #[test]
    fn a_console_run_reads_gold_on_every_bucket_through_both_catalogs() {
        let g = Grant {
            subject: "job_console_r0123456789abcdef0123456789abcdef".into(),
            namespace: "quality_gold".into(),
            tables: vec!["*".into()],
            privileges: vec![Privilege::Select],
            rows: None,
            masked: Vec::new(),
        };
        let a = Catalogs::of(Some("datos-a")).unwrap();
        // The platform named in `buckets` too: given once.
        let placed = place_grants(vec![g], &Default::default(), &[Catalogs::platform(), a]);
        let ns: Vec<&str> = placed.iter().map(|g| g.namespace.as_str()).collect();
        assert_eq!(
            ns,
            [
                "lake_qd_lake.quality_gold",
                "gold_qd_lake.quality_gold",
                "lake_datos_a.quality_gold",
                "gold_datos_a.quality_gold"
            ]
        );
    }
}

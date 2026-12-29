//! Two sources that reach one database engine through different addresses
//! or ports (`quality::source_engine`): one notification per pair
//! (`quality:same-engine:<a>:<b>`, `notice`), removed once they no longer
//! share it. It names both sources, so it is for whoever may manage both
//! (`quality:ManageSources` on `source/<a>` and on `source/<b>`, an "all
//! of" audience; a core without it is told `source/*`, as before): someone
//! who may see only one of them is not told the other's name.

use serde_json::json;
use sqlx::PgPool;

use super::{audience_all, body, both, fact, key, Notice, State};

/// Two sources on one engine, the names in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SameEngine {
    pub a: String,
    pub b: String,
    pub driver: String,
    /// The engine's own name.
    pub engine: String,
}

/// The pair's notification.
pub fn same_engine(p: &SameEngine) -> Notice {
    let values = [
        ("a", p.a.clone()),
        ("b", p.b.clone()),
        ("engine", p.engine.clone()),
    ];
    // A PostgreSQL source is the same database, on the server or on a
    // replica of it (they share its system identifier).
    let postgres = p.driver == "postgres";
    let title = if postgres {
        "sameEngine.titlePostgres"
    } else {
        "sameEngine.title"
    };
    let mut b = body(
        State::Notice,
        both(title, &values, 200),
        audience_all(&[
            (crate::source_api::MANAGE, &format!("source/{}", p.a)),
            (crate::source_api::MANAGE, &format!("source/{}", p.b)),
        ]),
    );
    // A SQL Server source adds the other databases of its server (0108).
    let detail = if p.driver == "sqlserver" {
        "sameEngine.detailDatabases"
    } else if postgres {
        "sameEngine.detailPostgres"
    } else {
        "sameEngine.detail"
    };
    b["detail"] = both(detail, &values, 2000);
    b["facts"] = json!([
        fact("sources", format!("{}, {}", p.a, p.b)),
        fact("engine", &p.engine),
    ]);
    b["link"] = json!("/apps/quality/sources");
    Notice {
        key: key("same-engine", &[&p.a, &p.b]),
        body: b,
        version: None,
        removable: true,
    }
}

/// Every pair of sources on one engine now.
pub async fn read(pool: &PgPool) -> Result<Vec<SameEngine>, sqlx::Error> {
    let engines = crate::source_engine_store::engines(pool).await?;
    let drivers: Vec<(String, String)> = sqlx::query_as("SELECT name, driver FROM quality.sources")
        .fetch_all(pool)
        .await?;
    let driver_of = |n: &str| {
        drivers
            .iter()
            .find(|(name, _)| name == n)
            .map(|(_, d)| d.clone())
            .unwrap_or_default()
    };
    let mut out = Vec::new();
    for (a, e) in &engines {
        for b in e.others.iter().filter(|b| a.as_str() < b.as_str()) {
            out.push(SameEngine {
                a: a.clone(),
                b: b.clone(),
                driver: driver_of(a),
                engine: e.label.clone(),
            });
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pair_is_told_once_to_whoever_manages_both_sources() {
        let p = SameEngine {
            a: "agencias".into(),
            b: "sqlserver".into(),
            driver: "sqlserver".into(),
            engine: "SQLSRV01".into(),
        };
        let n = same_engine(&p);
        assert_eq!(n.key, "quality:same-engine:agencias:sqlserver");
        assert!(n.removable);
        assert_eq!(n.body["state"], "notice");
        assert_eq!(
            n.body["audience"],
            json!({"all": [
                {"action": "quality:ManageSources", "resource": "source/agencias"},
                {"action": "quality:ManageSources", "resource": "source/sqlserver"}
            ]})
        );
        // An older core is told whoever manages every source.
        assert_eq!(
            crate::notices::older_audience(&n.body["audience"]),
            Some(json!({"action": "quality:ManageSources", "resource": "source/*"}))
        );
        let es = n.body["title"]["es"].as_str().unwrap();
        assert!(es.contains("agencias") && es.contains("sqlserver"), "{es}");
        let detail = n.body["detail"]["es"].as_str().unwrap();
        assert!(
            detail.contains("SQLSRV01") && detail.contains("bases"),
            "{detail}"
        );
        assert!(n.body["detail"]["en"]
            .as_str()
            .unwrap()
            .contains("databases"));
        let pg = same_engine(&SameEngine {
            driver: "postgres".into(),
            ..p
        });
        assert!(pg.body["detail"]["en"]
            .as_str()
            .unwrap()
            .contains("replica"));
        assert!(pg.body["title"]["es"]
            .as_str()
            .unwrap()
            .contains("misma base"));
        for lang in ["es", "en"] {
            for part in ["title", "detail"] {
                let t = pg.body[part][lang].as_str().unwrap();
                assert!(!t.contains("quality.notifications"), "{t}");
            }
        }
    }
}

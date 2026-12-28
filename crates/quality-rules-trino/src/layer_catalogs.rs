//! A layers bucket's three Trino catalogs (decision 0114, layers per
//! bucket), made by gold's install as `qd-admin`: `lake_<s>` (jobs),
//! `lake_maint_<s>` (prepare, maintain) and `gold_<s>` (people, read-only),
//! each engine-trino's `lake`, `lake_maint` or `gold` with the bucket as
//! its warehouse and the bucket's own query-engine key, written as the
//! run's `secret` placeholders the job runner fills (never in a bundle).

use quality::layers_bucket::Catalogs;
use quality_rules_sql::quote_text;

use crate::{quoted, Error, Statement};

/// What each of the three differs in: its catalog and its security and
/// maintenance settings, as engine-trino's own files say them.
fn settings(kind: Kind) -> &'static [(&'static str, &'static str)] {
    match kind {
        Kind::Lake => &[
            ("iceberg.security", "ALLOW_ALL"),
            ("iceberg.expire-snapshots.min-retention", "36500d"),
            ("iceberg.remove-orphan-files.min-retention", "36500d"),
        ],
        Kind::Maint => &[
            ("iceberg.security", "ALLOW_ALL"),
            ("iceberg.remove-orphan-files.min-retention", "36500d"),
        ],
        Kind::Gold => &[("iceberg.security", "READ_ONLY")],
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Lake,
    Maint,
    Gold,
}

/// The settings every one of them shares (engine-trino's
/// `etc/catalog/lake_qd_lake.properties`, the endpoint from the engine's
/// environment, which every node has).
const SHARED: &[(&str, &str)] = &[
    ("iceberg.catalog.type", "rest"),
    (
        "iceberg.rest-catalog.uri",
        "${ENV:TRINO_LAKE_S3_URL}/iceberg",
    ),
    ("iceberg.rest-catalog.security", "SIGV4"),
    ("iceberg.rest-catalog.signing-name", "s3"),
    ("iceberg.rest-catalog.connection-timeout", "5s"),
    ("iceberg.rest-catalog.socket-timeout", "60s"),
    ("iceberg.add-files-procedure.enabled", "false"),
    ("iceberg.register-table-procedure.enabled", "false"),
    ("fs.s3.enabled", "true"),
    ("fs.cache.enabled", "false"),
    ("s3.endpoint", "${ENV:TRINO_LAKE_S3_URL}"),
    ("s3.region", "us-east-1"),
    ("s3.path-style-access", "true"),
    ("s3.socket-connect-timeout", "5s"),
    ("s3.socket-timeout", "30s"),
    ("s3.max-error-retries", "3"),
];

/// The placeholders a bucket's key goes by in an install's bundle (the
/// `n`th layers bucket of the install's parameters).
pub fn layer_key_names(n: usize) -> (String, String) {
    (format!("layers_{n}_access"), format!("layers_{n}_secret"))
}

/// `bucket`'s three catalogs: dropped first when `recreate` (a new key
/// revision, or other settings), else made only when missing. `access` and
/// `secret` are placeholder names.
pub fn layer_catalogs(
    bucket: &str,
    access: &str,
    secret: &str,
    recreate: bool,
) -> Result<Vec<Statement>, Error> {
    let c = Catalogs::of(Some(bucket))
        .filter(|c| !c.is_platform())
        .ok_or_else(|| Error::BadPlaceholder(bucket.to_owned()))?;
    if !quality::bundle::is_statement_id(access) || !quality::bundle::is_statement_id(secret) {
        return Err(Error::BadPlaceholder(format!("{access} {secret}")));
    }
    let mut out = Vec::new();
    for (name, kind) in [
        (&c.lake, Kind::Lake),
        (&c.maint, Kind::Maint),
        (&c.gold, Kind::Gold),
    ] {
        let catalog = quoted(name)?;
        if recreate {
            out.push(Statement {
                sql: format!("DROP CATALOG IF EXISTS {catalog}"),
            });
        }
        let mut props = vec![format!(
            "\"iceberg.rest-catalog.warehouse\" = {}",
            quote_text(bucket)?
        )];
        for (k, v) in SHARED.iter().chain(settings(kind)) {
            props.push(format!("\"{k}\" = {}", quote_text(v)?));
        }
        props.push(format!("\"s3.aws-access-key\" = {{{{{access}}}}}"));
        props.push(format!("\"s3.aws-secret-key\" = {{{{{secret}}}}}"));
        out.push(Statement {
            sql: format!(
                "CREATE CATALOG IF NOT EXISTS {catalog} USING iceberg WITH ({})",
                props.join(", ")
            ),
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_catalogs_on_the_bucket_with_its_key_as_placeholders() {
        let (a, s) = layer_key_names(1);
        let all = layer_catalogs("datos-a", &a, &s, false).unwrap();
        assert_eq!(all.len(), 3);
        assert!(all[0]
            .sql
            .starts_with("CREATE CATALOG IF NOT EXISTS \"lake_datos_a\" USING iceberg WITH ("));
        assert!(all[1].sql.contains("\"lake_maint_datos_a\""));
        assert!(all[2].sql.contains("\"gold_datos_a\""));
        assert!(all[2].sql.contains("\"iceberg.security\" = 'READ_ONLY'"));
        for st in &all {
            assert!(st
                .sql
                .contains("\"iceberg.rest-catalog.warehouse\" = 'datos-a'"));
            assert!(st
                .sql
                .contains("\"s3.aws-access-key\" = {{layers_1_access}}"));
            assert!(st
                .sql
                .contains("\"s3.aws-secret-key\" = {{layers_1_secret}}"));
            assert!(!st.sql.contains("TRINO_LAKE_ACCESS_KEY"));
            assert_eq!(
                quality::bundle::tokens(&st.sql).unwrap(),
                ["layers_1_access", "layers_1_secret"]
            );
        }
        let again = layer_catalogs("datos-a", &a, &s, true).unwrap();
        assert_eq!(again.len(), 6);
        assert_eq!(again[0].sql, "DROP CATALOG IF EXISTS \"lake_datos_a\"");
        assert!(layer_catalogs("qd-lake", &a, &s, false).is_err());
        assert!(layer_catalogs("maint", &a, &s, false).is_err());
    }
}

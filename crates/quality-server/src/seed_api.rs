//! The seed for the update agent (decision 0110, `qd config seed`): the
//! agent sows the applied configuration release's seed on the master and
//! makes the platform's calls of it itself, with its machine certificate
//! (`OU=updater`, as for the configuration releases: Traefik verified it
//! on the internal entry point and passes its subject), on
//! `/modules/quality/updater/v1/seed/…`. No person's session and no
//! account's password is needed on the master.
//!
//! The calls are the people's routes of the seed, the same handlers, with
//! a [`Caller`] of the agent's machine that may only view and manage the
//! sources a configuration release declared (`quality.declared_sources`),
//! and only these:
//!
//! | Call | Does |
//! | --- | --- |
//! | `GET …/seed/quality/sources` | the sources it may see: the declared ones that are saved |
//! | `PUT …/seed/quality/sources/{name}` | the declared source saved with the seed's server and reader |
//! | `GET …/seed/quality/sources/{name}/seed` | the source's seed history |
//! | `POST …/seed/quality/sources/{name}/seed` | a step applied or undone |
//! | `POST …/seed/quality/sources/{name}/tables` | its tables listed again |
//!
//! Anything else answers 403. Each change is recorded in the core's audit
//! chain under the agent's machine, as the configuration's steps are; the
//! seed's history names it `updater/<machine>`.

use std::collections::BTreeSet;
use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::{Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use contracts::{Access, AuditEntry, AuditTrail, Caller, Change, ModuleRegistry, ViewDetail};
use quality_store::PgPool;
use reqwest::Method as CoreMethod;
use serde_json::json;

use crate::configuration_api::{require_updater, Updater};
use crate::core::Core;

/// Where the routes are, on the module's internal route.
pub(crate) const PREFIX: &str = "/updater/v1/seed";

const VIEW: &str = "quality:ViewSources";
const MANAGE: &str = "quality:ManageSources";

#[derive(Clone)]
struct Seed {
    pool: PgPool,
    trail: Arc<dyn AuditTrail>,
}

/// The routes, for the update agent's certificate alone.
pub(crate) fn routes(modules: &ModuleRegistry, pool: PgPool, core: Arc<Core>) -> Router {
    router(modules.user_router(), pool, Arc::new(AgentTrail(core)))
}

/// `people` (the module's routes for people) behind the agent's checks.
fn router(people: Router, pool: PgPool, trail: Arc<dyn AuditTrail>) -> Router {
    let calls = people
        .layer(axum::middleware::from_fn_with_state(
            Seed { pool, trail },
            agent_caller,
        ))
        .layer(axum::middleware::from_fn(only_the_seed));
    Router::new()
        .nest(PREFIX, calls)
        .layer(axum::middleware::from_fn(require_updater))
}

fn refused(status: StatusCode, error: &str) -> Response {
    (status, Json(json!({ "error": error }))).into_response()
}

/// Whether `method` on `path` (under [`PREFIX`]) is one of the seed's calls.
pub(crate) fn is_seed_call(method: &Method, path: &str) -> bool {
    let parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    let named = |p: &&str| !p.is_empty();
    match parts.as_slice() {
        ["quality", "sources"] => method == Method::GET,
        ["quality", "sources", name] if named(name) => method == Method::PUT,
        ["quality", "sources", name, "seed"] if named(name) => {
            method == Method::GET || method == Method::POST
        }
        ["quality", "sources", name, "tables"] if named(name) => method == Method::POST,
        _ => false,
    }
}

/// Only the seed's calls pass.
async fn only_the_seed(request: Request, next: Next) -> Response {
    if is_seed_call(request.method(), request.uri().path()) {
        next.run(request).await
    } else {
        refused(StatusCode::FORBIDDEN, "the seed's calls only")
    }
}

/// The agent's [`Caller`]: the sources the releases declared, read now.
async fn agent_caller(State(seed): State<Seed>, mut request: Request, next: Next) -> Response {
    let Some(Updater(machine)) = request.extensions().get::<Updater>().cloned() else {
        return refused(StatusCode::FORBIDDEN, "the update agent's certificate only");
    };
    let declared: Vec<(String,)> = match sqlx::query_as("SELECT name FROM quality.declared_sources")
        .fetch_all(&seed.pool)
        .await
    {
        Ok(rows) => rows,
        Err(e) => {
            tracing::error!("updater/v1 seed: the declared sources: {e}");
            return refused(StatusCode::SERVICE_UNAVAILABLE, "unavailable");
        }
    };
    let caller = Caller::new(
        format!("updater/{machine}"),
        Some(machine),
        "updater".into(),
        Some("qd config seed".into()),
        Arc::new(DeclaredSources(
            declared
                .into_iter()
                .map(|(n,)| format!("source/{n}"))
                .collect(),
        )),
        seed.trail,
    );
    request.extensions_mut().insert(caller);
    next.run(request).await
}

/// What the agent may do: view and manage the declared sources.
struct DeclaredSources(BTreeSet<String>);

impl Access for DeclaredSources {
    fn can(&self, action: &str, resource: &str) -> bool {
        matches!(action, VIEW | MANAGE) && self.0.contains(resource)
    }

    fn can_some(&self, action: &str) -> bool {
        matches!(action, VIEW | MANAGE) && !self.0.is_empty()
    }
}

/// The core's audit chain, under the agent's machine (as
/// [`crate::configuration_api`] records).
struct AgentTrail(Arc<Core>);

fn event(change: Change) -> &'static str {
    match change {
        Change::Created => "created",
        Change::Changed => "changed",
        Change::SecretsChanged => "secrets_changed",
        Change::Deleted => "deleted",
        Change::Ran => "ran",
        Change::Approved => "approved",
        Change::Viewed => "viewed",
    }
}

#[async_trait::async_trait]
impl AuditTrail for AgentTrail {
    async fn record(&self, by: &Caller, entry: &AuditEntry) -> Result<(), String> {
        let body = json!({
            "event": event(entry.change),
            "service_account": by.service_account,
            "action": entry.action,
            "resource": entry.resource,
            "ip": by.ip,
            "user_agent": by.user_agent,
        });
        self.0
            .call(CoreMethod::POST, "/v1/audit", Some(&body))
            .await
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    async fn record_view(&self, _: &Caller, _: &AuditEntry, _: &ViewDetail) -> Result<(), String> {
        Err("the seed views no values".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use quality::source_store::Sealer;
    use serde_json::Value;
    use std::sync::Mutex;
    use tower::ServiceExt;

    const AGENT: &str =
        "Subject%3D%22O%3Dqd%2COU%3Dupdater%2CCN%3Dqd-master%22%3BSerialNumber%3D%221%22";
    const LAKE: &str = "Subject%3D%22O%3Dqd%2COU%3Dlake%2CCN%3Dlake-1%22%3BSerialNumber%3D%222%22";

    struct Plain;
    impl Sealer for Plain {
        fn seal(&self, plain: &str) -> Result<String, String> {
            Ok(format!("sealed:{plain}"))
        }
        fn open(&self, sealed: &str) -> Result<String, String> {
            Ok(sealed.strip_prefix("sealed:").ok_or("not sealed")?.into())
        }
    }

    #[derive(Default)]
    struct Log(Mutex<Vec<(Option<String>, String)>>);
    #[async_trait::async_trait]
    impl AuditTrail for Log {
        async fn record(&self, by: &Caller, entry: &AuditEntry) -> Result<(), String> {
            self.0
                .lock()
                .unwrap()
                .push((by.service_account.clone(), entry.resource.clone()));
            Ok(())
        }
    }

    async fn call(
        app: &Router,
        cert: Option<&str>,
        method: &str,
        uri: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut req = axum::http::Request::builder().method(method).uri(uri);
        if let Some(c) = cert {
            req = req.header("x-forwarded-tls-client-cert-info", c);
        }
        if body.is_some() {
            req = req.header("content-type", "application/json");
        }
        let body = body.map_or_else(Body::empty, |b| Body::from(b.to_string()));
        let res = app.clone().oneshot(req.body(body).unwrap()).await.unwrap();
        let status = res.status();
        let bytes = axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    /// The routes on an ephemeral PostgreSQL with a declared source
    /// (`sqlserver`, not saved) and a saved one no release declared.
    async fn seeded() -> (testkit::TestDb, Router, Arc<Log>) {
        use contracts::Module;
        use quality::module::QualityModule;
        use quality_store::module_migrations::PgModuleMigrator;

        let db = testkit::spawn_test_db().await;
        sqlx::query("CREATE ROLE qd_queue LOGIN PASSWORD 'queue'")
            .execute(&db.pool)
            .await
            .unwrap();
        let mut migrator = PgModuleMigrator::load(&db.pool).await.unwrap();
        ModuleRegistry::new()
            .register(QualityModule::default())
            .run_migrations(&mut migrator)
            .unwrap();
        migrator.run(&db.pool).await.unwrap();
        for sql in [
            "INSERT INTO quality.declared_sources (name, driver, fields, version) \
             VALUES ('sqlserver', 'sqlserver', '{\"port\": \"1433\"}', '0.3.0')",
            "INSERT INTO quality.sources (name, driver, fields, secrets) \
             VALUES ('other', 'sqlserver', '{\"host\": \"db.example\"}', 'sealed:{}')",
        ] {
            sqlx::query(sql).execute(&db.pool).await.unwrap();
        }
        let people = QualityModule::default()
            .with_sources(db.pool.clone(), Arc::new(Plain), None)
            .user_router();
        let log = Arc::new(Log::default());
        let app = router(people, db.pool.clone(), log.clone());
        (db, app, log)
    }

    /// The seed's calls as the agent makes them: the declared source
    /// saved, a step recorded under the agent's machine, every other source
    /// and call refused. Synthetic values.
    #[tokio::test]
    async fn the_agent_sows_the_declared_source_and_nothing_else() {
        let (_db, app, log) = seeded().await;
        let base = "/updater/v1/seed/quality/sources";

        let source = json!({
            "driver": "sqlserver",
            "fields": { "host": "10.0.0.9", "port": "1433", "database": "SowTest",
                        "trust_server_certificate": "true" },
            "secrets": { "user": "qd_reader", "password": "synthetic-1" },
        });
        let (status, _) = call(
            &app,
            None,
            "PUT",
            &format!("{base}/sqlserver"),
            Some(source.clone()),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "no certificate");
        let (status, _) = call(
            &app,
            Some(LAKE),
            "PUT",
            &format!("{base}/sqlserver"),
            Some(source.clone()),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "another machine");
        let (status, _) = call(
            &app,
            Some(AGENT),
            "PUT",
            &format!("{base}/sqlserver"),
            Some(source.clone()),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let (status, _) = call(
            &app,
            Some(AGENT),
            "PUT",
            &format!("{base}/other"),
            Some(source.clone()),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "not declared");
        let (status, listed) = call(&app, Some(AGENT), "GET", base, None).await;
        assert_eq!(status, StatusCode::OK);
        let names: Vec<&str> = listed
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["sqlserver"]);
        assert!(!listed.to_string().contains("synthetic-1"));

        let step = json!({ "step": "0001-tables", "hash": format!("sha256:{}", "ab".repeat(32)),
                           "release": "0.3.0 (v0.3.0)", "event": "applied", "rows": {} });
        let (status, seen) = call(
            &app,
            Some(AGENT),
            "POST",
            &format!("{base}/sqlserver/seed"),
            Some(step),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{seen}");
        assert_eq!(seen["steps"][0]["recorded_by"], "updater/qd-master");
        let (status, seen) = call(
            &app,
            Some(AGENT),
            "GET",
            &format!("{base}/sqlserver/seed"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(seen["steps"][0]["state"], "applied");

        let audited = log.0.lock().unwrap().clone();
        assert!(audited
            .iter()
            .all(|(by, _)| by.as_deref() == Some("qd-master")));
        assert!(audited.iter().any(|(_, r)| r == "source/sqlserver"));
        assert!(audited
            .iter()
            .any(|(_, r)| r.starts_with("source/sqlserver/seed/")));
    }

    #[test]
    fn only_the_seed_s_calls_pass() {
        for (m, p) in [
            (Method::GET, "/quality/sources"),
            (Method::PUT, "/quality/sources/sqlserver"),
            (Method::GET, "/quality/sources/sqlserver/seed"),
            (Method::POST, "/quality/sources/sqlserver/seed"),
            (Method::POST, "/quality/sources/sqlserver/tables"),
        ] {
            assert!(is_seed_call(&m, p), "{m} {p}");
        }
        for (m, p) in [
            (Method::DELETE, "/quality/sources/sqlserver"),
            (Method::GET, "/quality/sources/sqlserver/tables"),
            (Method::POST, "/quality/sources/sqlserver/records"),
            (Method::GET, "/quality/declared-sources"),
            (Method::GET, "/quality/drivers"),
            (Method::GET, "/quality/datasets"),
            (Method::PUT, "/quality/sources/"),
            (Method::POST, "/quality/campaigns"),
            (Method::GET, "/quality/sources/a/seed/x"),
        ] {
            assert!(!is_seed_call(&m, p), "{m} {p}");
        }
    }

    #[test]
    fn the_agent_may_only_view_and_manage_the_declared_sources() {
        let a = DeclaredSources(["source/sqlserver".to_string()].into());
        assert!(a.can(VIEW, "source/sqlserver"));
        assert!(a.can(MANAGE, "source/sqlserver"));
        assert!(!a.can(MANAGE, "source/other"));
        assert!(!a.can("quality:ViewPersonalData", "source/sqlserver"));
        assert!(!a.can("quality:ManageDatasets", "*"));
        assert!(a.can_some(MANAGE));
        assert!(!a.can_every(MANAGE, "source"));
        assert!(!DeclaredSources(BTreeSet::new()).can_some(VIEW));
    }

    /// Every other call, another machine's certificate and another
    /// source's seed are refused.
    #[tokio::test]
    async fn the_agent_s_other_calls_are_refused() {
        let (_db, app, _) = seeded().await;
        let base = "/updater/v1/seed/quality/sources";
        for (method, uri) in [
            ("DELETE", format!("{base}/sqlserver")),
            (
                "GET",
                "/updater/v1/seed/quality/declared-sources".to_string(),
            ),
            ("GET", "/updater/v1/seed/quality/datasets".to_string()),
            ("POST", format!("{base}/sqlserver/records")),
        ] {
            let (status, body) = call(&app, Some(AGENT), method, &uri, None).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}");
            assert_eq!(body["error"], "the seed's calls only");
        }
        let (status, _) = call(
            &app,
            Some(AGENT),
            "GET",
            &format!("{base}/other/seed"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "another source's seed");
    }
}

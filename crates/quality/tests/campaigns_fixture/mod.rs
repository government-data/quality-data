//! The campaigns' tests' fixture: an ephemeral PostgreSQL with the
//! module's schema, a synthetic advisors' directory, fake accounts and
//! mail, people by what they may do, and the audit they leave.

#![allow(dead_code)]

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::{Extension, Router};
use contracts::{Access, AuditEntry, AuditTrail, Caller, Module, ModuleRegistry};
use quality::campaigns::accounts::{Account, Accounts};
use quality::campaigns_api::CampaignServices;
use quality::catalog::{Catalog, CatalogSnapshot, DatasetMapping, RulesSource};
use quality::module::QualityModule;
use quality_store::module_migrations::PgModuleMigrator;
use serde_json::{json, Value};
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use tower::ServiceExt;

pub(crate) const EDITOR: &str = "00000000-0000-0000-0000-0000000000e1";
pub(crate) const STEWARD: &str = "00000000-0000-0000-0000-0000000000f2";
pub(crate) const NOBODY: &str = "00000000-0000-0000-0000-0000000000d3";
/// Views the rules of `loans` only, none of `clients`.
pub(crate) const OUTSIDER: &str = "00000000-0000-0000-0000-0000000000c4";
/// The account advisor 5001 already has.
pub(crate) const HAS_ACCOUNT: &str = "00000000-0000-0000-0000-0000000000a1";

/// The catalog: `clients` with a rule campaigns follow (`auto`, the
/// default) and one they never do; `audit` with only the latter.
pub(crate) struct Rules;

#[async_trait]
impl Catalog for Rules {
    async fn snapshot(&self, dataset: &str) -> Result<Option<CatalogSnapshot>, String> {
        let rules = match dataset {
            "clients" => {
                "dataset: clients\nrules:\n  \
                          - { id: R1, field: Phone, check: required, alert: a }\n  \
                          - { id: R2, field: Phone, check: unique, alert: b, campaign: false }\n"
            }
            "audit" => {
                "dataset: audit\nrules:\n  \
                        - { id: R2, field: Phone, check: unique, alert: b, campaign: false }\n"
            }
            _ => return Ok(None),
        };
        Ok(Some(CatalogSnapshot {
            commit: "c0ffee".into(),
            mapping: format!(
                "dataset: {dataset}\nsource: {dataset}\nfields:\n  Phone: {{ column: phone, type: text }}\n"
            ),
            rules: vec![RulesSource {
                file: "Phone.yaml".into(),
                yaml: rules.into(),
            }],
            others: Vec::new(),
        }))
    }

    async fn mappings(&self) -> Result<Vec<DatasetMapping>, String> {
        Ok(Vec::new())
    }
}

/// A campaign over `clients` named `name`, every advisor, December 2026.
pub(crate) fn campaign(name: &str) -> Value {
    json!({
        "name": name,
        "datasets": ["clients"],
        "rules": {"kind": "marked", "dimensions": []},
        "advisors": {"kind": "all"},
        "starts_on": "2026-12-01",
        "ends_on": "2026-12-31",
        "goal": {"kind": "close_percent", "target": 50},
        "schedule": {"every": "weekly", "time": "08:00"}
    })
}

/// What each person may do: the editor edits and views `clients`' rules,
/// the steward also approves them, the outsider views `loans`' only,
/// nobody nothing.
struct Person(&'static str);
impl Access for Person {
    fn can(&self, action: &str, resource: &str) -> bool {
        if self.0 == OUTSIDER {
            return action == "quality:ViewRules" && resource == "catalog/loans";
        }
        let editing = matches!(action, "quality:ViewRules" | "quality:EditRules");
        let approving = action == "quality:ApproveRules";
        resource == "catalog/clients"
            && match self.0 {
                EDITOR => editing,
                STEWARD => editing || approving,
                _ => false,
            }
    }
    fn can_some(&self, action: &str) -> bool {
        self.can(action, "catalog/clients") || self.can(action, "catalog/loans")
    }
}

#[derive(Default)]
pub(crate) struct Log(Mutex<Vec<AuditEntry>>);
#[async_trait::async_trait]
impl AuditTrail for Log {
    async fn record(&self, _: &Caller, entry: &AuditEntry) -> Result<(), String> {
        self.0.lock().unwrap().push(entry.clone());
        Ok(())
    }
}

/// Accounts by e-mail: advisor 5001's exists and is active; invited ones
/// are pending, each activation link numbered.
#[derive(Default)]
pub(crate) struct FakeAccounts {
    pub(crate) invited: Mutex<Vec<String>>,
    /// Other active accounts: e-mail and id.
    pub(crate) others: Mutex<Vec<(String, String)>>,
    pub(crate) links: Mutex<Vec<(String, String)>>,
    no_mail: AtomicBool,
}

impl FakeAccounts {
    pub(crate) fn set_mail(&self, on: bool) {
        self.no_mail.store(!on, Ordering::SeqCst);
    }
}

#[async_trait::async_trait]
impl Accounts for FakeAccounts {
    async fn by_email(&self) -> Result<BTreeMap<String, Account>, String> {
        let mut out = BTreeMap::new();
        out.insert(
            "a5001@example.com".to_string(),
            Account {
                id: HAS_ACCOUNT.into(),
                pending: false,
            },
        );
        for (email, id) in self.others.lock().unwrap().iter() {
            let (id, pending) = (id.clone(), false);
            out.insert(email.clone(), Account { id, pending });
        }
        for (i, email) in self.invited.lock().unwrap().iter().enumerate() {
            let id = format!("00000000-0000-0000-0000-{i:012}");
            out.insert(email.clone(), Account { id, pending: true });
        }
        Ok(out)
    }
    async fn invite(&self, email: &str) -> Result<String, String> {
        let mut invited = self.invited.lock().unwrap();
        invited.push(email.to_string());
        Ok(format!("00000000-0000-0000-0000-{:012}", invited.len() - 1))
    }
    async fn activation_link(&self, account: &str, next: &str) -> Result<Option<String>, String> {
        if account == HAS_ACCOUNT || self.others.lock().unwrap().iter().any(|o| o.1 == account) {
            return Ok(None);
        }
        let mut links = self.links.lock().unwrap();
        let link = format!(
            "https://qd.example.com/activate?next={next}#t{}",
            links.len()
        );
        links.push((account.to_string(), link.clone()));
        Ok(Some(link))
    }
    fn mail_configured(&self) -> bool {
        !self.no_mail.load(Ordering::SeqCst)
    }
}

pub(crate) struct Fixture {
    _db: testkit::TestDb,
    pub(crate) pool: PgPool,
    pub(crate) accounts: Arc<FakeAccounts>,
    pub(crate) router: Router,
    pub(crate) log: Arc<Log>,
}

impl Fixture {
    pub(crate) async fn new() -> Self {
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
        let options = testkit::app_role(&db).await;
        sqlx::query("GRANT USAGE ON SCHEMA quality TO app")
            .execute(&db.pool)
            .await
            .unwrap();
        for t in [
            "advisors",
            "person_advisors",
            "campaigns",
            "campaign_sends",
            "campaign_deliveries",
            "campaign_progress",
            "campaign_invitations",
            "run_summary",
            "jobs",
            "advisor_delegations",
            "platform",
        ] {
            sqlx::query(&format!("ALTER TABLE quality.{t} OWNER TO app"))
                .execute(&db.pool)
                .await
                .unwrap();
        }
        let pool = PgPoolOptions::new()
            .max_connections(4)
            .connect_with(options)
            .await
            .unwrap();
        let accounts = Arc::new(FakeAccounts::default());
        let router = QualityModule::default()
            .with_campaigns(CampaignServices {
                pool: pool.clone(),
                accounts: accounts.clone(),
                catalog: Some(Arc::new(Rules)),
            })
            .user_router();
        Self {
            _db: db,
            pool,
            accounts,
            router,
            log: Arc::new(Log::default()),
        }
    }

    /// The directory: 5001 with an account, 5002 without, 5003 without an
    /// e-mail, 5004 inactive; all of office 101.
    pub(crate) async fn directory(&self) {
        for (code, email, active) in [
            ("5001", Some("a5001@example.com"), true),
            ("5002", Some("a5002@example.com"), true),
            ("5003", None, true),
            ("5004", Some("a5004@example.com"), false),
        ] {
            sqlx::query(
                "INSERT INTO quality.advisors (code, email, office, active, run) \
                 VALUES ($1, $2, '101', $3, 'r1')",
            )
            .bind(code)
            .bind(email)
            .bind(active)
            .execute(&self.pool)
            .await
            .unwrap();
        }
    }

    /// The audit entries: action, resource and change.
    pub(crate) fn audited(&self) -> Vec<(String, String, String)> {
        self.log
            .0
            .lock()
            .unwrap()
            .iter()
            .map(|e| {
                (
                    e.action.to_string(),
                    e.resource.clone(),
                    format!("{:?}", e.change),
                )
            })
            .collect()
    }

    pub(crate) async fn call(
        &self,
        who: &'static str,
        method: &str,
        uri: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let caller = Caller::new(
            who.into(),
            None,
            "192.0.2.1".into(),
            None,
            Arc::new(Person(who)),
            self.log.clone(),
        );
        let mut req = Request::builder().method(method).uri(uri);
        if body.is_some() {
            req = req.header("content-type", "application/json");
        }
        let body = body.map_or_else(Body::empty, |b| Body::from(b.to_string()));
        let res = self
            .router
            .clone()
            .layer(Extension(caller))
            .oneshot(req.body(body).unwrap())
            .await
            .unwrap();
        let status = res.status();
        let bytes = axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    pub(crate) async fn get(&self, who: &'static str, uri: &str) -> (StatusCode, Value) {
        self.call(who, "GET", uri, None).await
    }
    pub(crate) async fn post(
        &self,
        who: &'static str,
        uri: &str,
        body: Value,
    ) -> (StatusCode, Value) {
        self.call(who, "POST", uri, Some(body)).await
    }
    pub(crate) async fn put(
        &self,
        who: &'static str,
        uri: &str,
        body: Value,
    ) -> (StatusCode, Value) {
        self.call(who, "PUT", uri, Some(body)).await
    }
    pub(crate) async fn delete(&self, who: &'static str, uri: &str) -> StatusCode {
        self.call(who, "DELETE", uri, None).await.0
    }
}

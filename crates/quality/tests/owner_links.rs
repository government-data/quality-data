//! A person's owner link (decision 0098, rulings 1 and 4) on an
//! ephemeral PostgreSQL: linked by e-mail against the owners' directory,
//! in any case, again when the directory or the person changes; an
//! administrator's override left alone by the match and removed to link by
//! e-mail again; a supervisor's groups; a deleted account's link and
//! groups removed with it, and those of accounts deleted before swept;
//! each change audited, the administrators' behind `admin:ManageUsers`.
//! Synthetic rows only.

use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::{Extension, Router};
use contracts::{Access, AuditEntry, AuditTrail, Caller, Module, ModuleRegistry};
use quality::module::QualityModule;
use quality::owner_links::{link, Emails, Link, LinkAudit, Linker};
use quality_store::module_migrations::PgModuleMigrator;
use serde_json::{json, Value};
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use tower::ServiceExt;

const ANA: &str = "00000000-0000-0000-0000-0000000000a1";
const BEA: &str = "00000000-0000-0000-0000-0000000000b2";
const CY: &str = "00000000-0000-0000-0000-0000000000c3";

/// Ana's e-mail is one owner's in another case; Bea's is shared by two;
/// Cy's is nobody's.
struct People;
#[async_trait::async_trait]
impl Emails for People {
    async fn all(&self) -> Result<Vec<(String, String)>, String> {
        Ok(vec![
            (ANA.into(), "Ana.Owner@Example.com".into()),
            (BEA.into(), "shared@example.com".into()),
            (CY.into(), "cy@example.org".into()),
        ])
    }
    async fn of(&self, account: &str) -> Result<Option<String>, String> {
        Ok(self
            .all()
            .await?
            .into_iter()
            .find(|(a, _)| a == account)
            .map(|(_, e)| e))
    }
}

#[derive(Default)]
struct Relinked(Mutex<Vec<String>>, Mutex<Vec<String>>);
#[async_trait::async_trait]
impl LinkAudit for Relinked {
    async fn relinked(&self, account: &str) -> Result<(), String> {
        self.0.lock().unwrap().push(account.into());
        Ok(())
    }
    async fn forgotten(&self, account: &str, what: &str, by: Option<&str>) -> Result<(), String> {
        let by = by.unwrap_or("sweep");
        self.1
            .lock()
            .unwrap()
            .push(format!("{account}/{what} by {by}"));
        Ok(())
    }
}

struct Admin(bool);
impl Access for Admin {
    fn can(&self, action: &str, _: &str) -> bool {
        self.0 && action == "admin:ManageUsers"
    }
    fn can_some(&self, action: &str) -> bool {
        self.can(action, "*")
    }
}

#[derive(Default)]
struct Log(Mutex<Vec<AuditEntry>>);
#[async_trait::async_trait]
impl AuditTrail for Log {
    async fn record(&self, _: &Caller, entry: &AuditEntry) -> Result<(), String> {
        self.0.lock().unwrap().push(entry.clone());
        Ok(())
    }
}

struct Fixture {
    _db: testkit::TestDb,
    pool: PgPool,
    linker: Arc<Linker>,
    relinked: Arc<Relinked>,
    router: Router,
    log: Arc<Log>,
}

async fn fixture() -> Fixture {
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
    for sql in [
        "GRANT USAGE ON SCHEMA quality TO app",
        "ALTER TABLE quality.owners OWNER TO app",
        "ALTER TABLE quality.person_owners OWNER TO app",
        "ALTER TABLE quality.group_supervisors OWNER TO app",
        "ALTER TABLE quality.owner_delegations OWNER TO app",
        "ALTER TABLE quality.platform OWNER TO app",
    ] {
        sqlx::query(sql).execute(&db.pool).await.unwrap();
    }
    let pool = PgPoolOptions::new()
        .max_connections(2)
        .connect_with(options)
        .await
        .unwrap();
    let relinked = Arc::new(Relinked::default());
    let linker = Arc::new(Linker::new(
        pool.clone(),
        Arc::new(People),
        relinked.clone(),
    ));
    let router = QualityModule::default()
        .with_links(linker.clone())
        .user_router();
    Fixture {
        _db: db,
        pool,
        linker,
        relinked,
        router,
        log: Arc::new(Log::default()),
    }
}

impl Fixture {
    async fn directory(&self, rows: &[(&str, &str, &str)]) {
        sqlx::query("DELETE FROM quality.owners")
            .execute(&self.pool)
            .await
            .unwrap();
        for (code, email, group) in rows {
            sqlx::query(
                "INSERT INTO quality.owners (code, email, group_code, active, run) \
                 VALUES ($1, $2, $3, true, 'r1')",
            )
            .bind(code)
            .bind(email)
            .bind(group)
            .execute(&self.pool)
            .await
            .unwrap();
        }
    }

    async fn link(&self, account: &str) -> Option<Link> {
        link(&self.pool, account).await.unwrap()
    }

    async fn call(
        &self,
        admin: bool,
        method: &str,
        uri: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let caller = Caller::new(
            ANA.into(),
            None,
            "192.0.2.1".into(),
            None,
            Arc::new(Admin(admin)),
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
}

fn by_email(code: &str) -> Option<Link> {
    Some(Link {
        owner: Some(code.into()),
        by_admin: false,
    })
}

#[tokio::test]
async fn people_are_linked_by_email_in_any_case_and_relinked_when_it_changes() {
    let f = fixture().await;
    f.directory(&[
        ("5001", "ana.owner@example.com", "101"),
        ("5002", "shared@example.com", "101"),
        ("5003", "shared@example.com", "102"),
    ])
    .await;
    assert_eq!(f.linker.relink_all().await.unwrap(), 1);
    assert_eq!(f.link(ANA).await, by_email("5001"));
    assert_eq!(
        f.link(BEA).await,
        None,
        "an e-mail of two owners links none"
    );
    assert_eq!(f.link(CY).await, None);
    // Again: nothing changes, nothing is audited again.
    assert_eq!(f.linker.relink_all().await.unwrap(), 0);
    assert_eq!(*f.relinked.0.lock().unwrap(), [ANA]);

    // Ana's e-mail moves to another code; Cy's appears.
    f.directory(&[
        ("5004", "ana.owner@example.com", "102"),
        ("5005", "cy@example.org", "102"),
    ])
    .await;
    assert!(f.linker.relink(ANA).await.unwrap(), "at sign-in");
    assert_eq!(f.link(ANA).await, by_email("5004"));
    assert_eq!(f.linker.relink_all().await.unwrap(), 1);
    assert_eq!(f.link(CY).await, by_email("5005"));
    // Gone from the directory: unlinked.
    f.directory(&[]).await;
    assert_eq!(f.linker.relink_all().await.unwrap(), 2);
    assert_eq!(f.link(ANA).await, None);
    assert_eq!(f.relinked.0.lock().unwrap().len(), 5);
}

/// An account made after the directory's cut (decision 0112): the core's
/// `core.account.changed` links that one account at once, with no other
/// relink; an administrator's override and the delegations stay.
#[tokio::test]
async fn an_account_made_after_the_directorys_cut_is_linked_by_its_event() {
    let f = fixture().await;
    f.directory(&[
        ("5001", "ana.owner@example.com", "101"),
        ("5005", "cy@example.org", "102"),
    ])
    .await;
    sqlx::query(
        "INSERT INTO quality.person_owners (account, owner, source) VALUES ($1, '7007', 'admin')",
    )
    .bind(ANA)
    .execute(&f.pool)
    .await
    .unwrap();
    assert_eq!(f.link(CY).await, None, "the cut ran before the account");
    assert!(f.linker.relink(CY).await.unwrap(), "its event");
    assert_eq!(f.link(CY).await, by_email("5005"));
    assert!(!f.linker.relink(CY).await.unwrap(), "twice is once");
    assert!(!f.linker.relink(ANA).await.unwrap(), "an override stays");
    assert_eq!(
        f.link(ANA).await,
        Some(Link {
            owner: Some("7007".into()),
            by_admin: true
        })
    );
    let unknown = "00000000-0000-0000-0000-0000000000ff";
    assert!(!f.linker.relink(unknown).await.unwrap(), "no such account");
    assert_eq!(*f.relinked.0.lock().unwrap(), [CY]);
}

#[tokio::test]
async fn an_administrator_overrides_a_link_and_the_match_leaves_it() {
    let f = fixture().await;
    f.directory(&[("5001", "ana.owner@example.com", "101")])
        .await;
    f.linker.relink_all().await.unwrap();
    let uri = format!("/quality/people/{ANA}/owner");

    assert_eq!(
        f.call(false, "GET", &uri, None).await.0,
        StatusCode::FORBIDDEN
    );
    let unknown = "/quality/people/00000000-0000-0000-0000-0000000000ff/owner";
    assert_eq!(
        f.call(true, "GET", unknown, None).await.0,
        StatusCode::NOT_FOUND
    );
    let (s, out) = f.call(true, "GET", &uri, None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        out,
        json!({"owner": "5001", "source": "email", "groups": []})
    );

    let (s, out) = f
        .call(true, "PUT", &uri, Some(json!({"owner": " 7007 "})))
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(out["owner"], "7007");
    assert_eq!(out["source"], "admin");
    assert_eq!(
        f.linker.relink_all().await.unwrap(),
        0,
        "the match leaves it"
    );
    assert!(!f.linker.relink(ANA).await.unwrap());
    let (_, out) = f
        .call(true, "PUT", &uri, Some(json!({"owner": null})))
        .await;
    assert_eq!(out, json!({"owner": null, "source": "admin", "groups": []}));
    let (s, _) = f
        .call(true, "PUT", &uri, Some(json!({"owner": "  "})))
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);

    // Removed: linked by e-mail again.
    let (s, out) = f.call(true, "DELETE", &uri, None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        out,
        json!({"owner": "5001", "source": "email", "groups": []})
    );
    let audited: Vec<String> = f
        .log
        .0
        .lock()
        .unwrap()
        .iter()
        .map(|e| e.resource.clone())
        .collect();
    assert_eq!(audited, vec![format!("person/{ANA}/owner"); 3]);
    assert!(f
        .log
        .0
        .lock()
        .unwrap()
        .iter()
        .all(|e| e.action == "quality:LinkOwners"));
}

#[tokio::test]
async fn a_group_supervisor_is_assigned_groups_of_the_directory() {
    let f = fixture().await;
    f.directory(&[
        ("5001", "ana.owner@example.com", "101"),
        ("5002", "b@example.com", "102"),
    ])
    .await;
    let (s, out) = f.call(true, "GET", "/quality/owner-groups", None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(out, json!({"groups": ["101", "102"]}));
    assert_eq!(
        f.call(false, "GET", "/quality/owner-groups", None).await.0,
        StatusCode::FORBIDDEN
    );
    let uri = format!("/quality/people/{BEA}/groups");
    let (s, out) = f
        .call(
            true,
            "PUT",
            &uri,
            Some(json!({"groups": ["102", " 101", "102"]})),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        out,
        json!({"owner": null, "source": "none", "groups": ["101", "102"]})
    );
    let (s, _) = f
        .call(true, "PUT", &uri, Some(json!({"groups": [""]})))
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    let groups = quality::owner_links::supervised_groups(&f.pool)
        .await
        .unwrap();
    assert_eq!(groups[BEA], ["101", "102"]);
    let codes = quality::owner_links::codes_of_groups(&f.pool)
        .await
        .unwrap();
    assert_eq!(codes["101"], ["5001"]);
    let last = f.log.0.lock().unwrap().last().cloned().unwrap();
    assert_eq!(last.resource, format!("person/{BEA}/groups"));
}

/// A deleted account's link and groups go with it, audited with who
/// deleted it; an account deleted before (no longer among the accounts)
/// is swept, by nobody; the live ones stay.
#[tokio::test]
async fn a_deleted_accounts_link_and_groups_are_removed_and_audited() {
    const GONE: &str = "00000000-0000-0000-0000-0000000000d4";
    let f = fixture().await;
    for (account, owner, source) in [
        (BEA, "5002", "admin"),
        (CY, "5003", "admin"),
        (GONE, "5004", "email"),
    ] {
        sqlx::query(
            "INSERT INTO quality.person_owners (account, owner, source) VALUES ($1, $2, $3)",
        )
        .bind(account)
        .bind(owner)
        .bind(source)
        .execute(&f.pool)
        .await
        .unwrap();
    }
    for (account, group) in [(BEA, "101"), (BEA, "102"), (GONE, "103")] {
        sqlx::query("INSERT INTO quality.group_supervisors (account, group_code) VALUES ($1, $2)")
            .bind(account)
            .bind(group)
            .execute(&f.pool)
            .await
            .unwrap();
    }
    assert!(f.linker.forget(BEA, Some(ANA)).await.unwrap());
    assert!(
        !f.linker.forget(BEA, Some(ANA)).await.unwrap(),
        "nothing left"
    );
    assert_eq!(f.link(BEA).await, None);
    // BEA and CY are live accounts: only GONE's rows are swept.
    assert_eq!(f.linker.forget_gone().await.unwrap(), 1);
    assert_eq!(f.linker.forget_gone().await.unwrap(), 0);
    let left: Vec<String> = sqlx::query_scalar(
        "SELECT account FROM quality.person_owners \
         UNION ALL SELECT account FROM quality.group_supervisors",
    )
    .fetch_all(&f.pool)
    .await
    .unwrap();
    assert_eq!(left, [CY]);
    assert_eq!(
        *f.relinked.1.lock().unwrap(),
        [
            format!("{BEA}/owner by {ANA}"),
            format!("{BEA}/groups by {ANA}"),
            format!("{GONE}/owner by sweep"),
            format!("{GONE}/groups by sweep"),
        ]
    );
}

async fn delegations_fixture() -> Fixture {
    let f = fixture().await;
    f.directory(&[
        ("5001", "ana.owner@example.com", "101"),
        ("5002", "other@example.com", "102"),
    ])
    .await;
    f.linker.relink_all().await.unwrap();
    f
}

fn delegation(owner: &str, delegate: &str, until: &str, reason: &str) -> Option<Value> {
    Some(json!({"owner": owner, "delegate": delegate, "until": until, "reason": reason}))
}

fn in_days(days: i64) -> String {
    (chrono::Utc::now().date_naive() + chrono::Duration::days(days)).to_string()
}

const DELEGATIONS: &str = "/quality/owner-delegations";

/// A delegation refused: by whoever may not manage people, a code not in
/// the directory, the person linked to it, nobody, a past day, no reason.
#[tokio::test]
async fn a_delegation_is_refused_unless_it_names_a_code_another_person_a_day_and_why() {
    let f = delegations_fixture().await;
    let until = in_days(7);
    assert_eq!(
        f.call(
            false,
            "POST",
            DELEGATIONS,
            delegation("5002", CY, &until, "x")
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    for (b, error) in [
        (delegation("9999", CY, &until, "vacaciones"), "owner"),
        (delegation("5001", ANA, &until, "vacaciones"), "delegate"),
        (
            delegation("5002", "nobody", &until, "vacaciones"),
            "delegate",
        ),
        (delegation("5002", CY, &in_days(-1), "x"), "until"),
        (delegation("5002", CY, &until, " "), "reason"),
    ] {
        let (status, out) = f.call(true, "POST", DELEGATIONS, b).await;
        assert_eq!(
            (status, out["error"].as_str()),
            (StatusCode::UNPROCESSABLE_ENTITY, Some(error))
        );
    }
    assert!(f.log.0.lock().unwrap().is_empty(), "nothing audited");
}

/// An owner's code delegated to another person until a day (the ruling
/// of 2026-12-07): made and revoked by an administrator, each audited by
/// the delegate, never by the code; the same live delegation twice
/// refused; listed with its state; the page lists the people and the
/// directory.
#[tokio::test]
async fn an_administrator_delegates_a_code_until_a_day_and_revokes_it() {
    let f = delegations_fixture().await;
    let until = in_days(7);
    let (status, out) = f
        .call(
            true,
            "POST",
            DELEGATIONS,
            delegation("5002", CY, &until, "vacaciones"),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{out}");
    let d = &out["delegations"][0];
    assert_eq!(
        (
            d["owner"].as_str(),
            d["delegate"].as_str(),
            d["state"].as_str()
        ),
        (Some("5002"), Some(CY), Some("live"))
    );
    let id = d["id"].as_str().unwrap().to_string();
    assert_eq!(
        f.call(
            true,
            "POST",
            DELEGATIONS,
            delegation("5002", CY, &until, "otra")
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        quality::owner_delegations::live(&f.pool)
            .await
            .unwrap()
            .get(CY),
        Some(&vec!["5002".to_string()])
    );

    let (_, page) = f.call(true, "GET", "/quality/owner-people", None).await;
    let person = |account: &str| {
        page["people"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["account"] == account)
            .unwrap()
            .clone()
    };
    assert_eq!(person(CY)["delegated"], json!(["5002"]));
    assert_eq!(
        (
            person(ANA)["owner"].as_str(),
            person(ANA)["source"].as_str()
        ),
        (Some("5001"), Some("email"))
    );
    assert_eq!(
        page["owners"][0],
        json!({"code": "5001", "group": "101", "active": true, "linked": [ANA]})
    );

    let revoke = format!("/quality/owner-delegations/{id}/revoke");
    let (status, out) = f.call(true, "POST", &revoke, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(out["delegations"][0]["state"], "revoked");
    assert_eq!(out["delegations"][0]["revoked_by"], ANA);
    assert_eq!(
        f.call(true, "POST", &revoke, None).await.0,
        StatusCode::CONFLICT
    );
    assert!(quality::owner_delegations::live(&f.pool)
        .await
        .unwrap()
        .is_empty());
    // Revoked, the same code may be delegated to that person again.
    assert_eq!(
        f.call(
            true,
            "POST",
            DELEGATIONS,
            delegation("5002", CY, &until, "otra vez")
        )
        .await
        .0,
        StatusCode::OK
    );
    let audited: Vec<String> = f
        .log
        .0
        .lock()
        .unwrap()
        .iter()
        .map(|e| format!("{} {:?} {}", e.action, e.change, e.resource))
        .collect();
    assert_eq!(audited.len(), 3);
    assert!(audited.iter().all(|r| r.starts_with("quality:LinkOwners")
        && r.contains(&format!("person/{CY}/delegation/"))
        && !r.contains("5002")));
}

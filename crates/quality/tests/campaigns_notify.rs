//! A campaign's e-mails (decision 0098, rulings 5 to 7) on an ephemeral
//! PostgreSQL, with a fake mailer: on approval its start is queued, one
//! delivery per targeted owner; each reachable owner gets one e-mail
//! with their own numbers and the dashboard's link, a pending account a
//! fresh activation link; a refused address is a bounce; the owners
//! without an e-mail or inactive are "not notified"; each outcome audited;
//! nothing is sent twice. Synthetic rows only.

mod campaigns_fixture;

use std::sync::{Arc, Mutex};

use axum::http::StatusCode;
use campaigns_fixture::{campaign, Fixture, EDITOR, STEWARD};
use chrono::Utc;
use quality::campaigns::digest::Digest;
use quality::campaigns::sender::{CampaignMail, MailFailure, Notifier, SendAudit};
use serde_json::json;
use uuid::Uuid;

#[derive(Default)]
struct Outbox(Mutex<Vec<Digest>>);
#[async_trait::async_trait]
impl CampaignMail for Outbox {
    async fn send(&self, d: &Digest) -> Result<(), MailFailure> {
        if d.to == "a5001@example.com" {
            return Err(MailFailure::Rejected);
        }
        self.0.lock().unwrap().push(d.clone());
        Ok(())
    }
}

#[derive(Default)]
struct Outcomes(Mutex<Vec<(String, String)>>);
#[async_trait::async_trait]
impl SendAudit for Outcomes {
    async fn delivered(&self, _: Uuid, who: &str, outcome: &str) -> Result<(), String> {
        self.0.lock().unwrap().push((who.into(), outcome.into()));
        Ok(())
    }
}

#[tokio::test]
async fn an_approved_campaign_mails_each_owner_once_and_records_the_outcome() {
    let f = Fixture::new().await;
    f.directory().await;
    let today = Utc::now().date_naive();
    let mut body = campaign("Diciembre");
    body["starts_on"] = json!(today.pred_opt().unwrap().to_string());
    body["ends_on"] = json!(today.succ_opt().unwrap().to_string());
    body["schedule"] = json!({"every": "daily", "time": "00:00", "timezone": "UTC"});
    let (_, created) = f.post(EDITOR, "/quality/campaigns", body).await;
    let id = created["id"].as_str().unwrap().to_string();
    let (status, _) = f
        .post(
            STEWARD,
            &format!("/quality/campaigns/{id}/approve"),
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    sqlx::query(
        "INSERT INTO quality.campaign_progress (campaign, dataset, owner, advisor, cut, run, \
         clients, icd, open_at_start, closed, open, overdue) \
         VALUES ($1, 'clients', '5002', '5002', '2026-11-30', 'r1', 10, 0.9, 8, 2, 6, 1)",
    )
    .bind(Uuid::parse_str(&id).unwrap())
    .execute(&f.pool)
    .await
    .unwrap();

    let outbox = Arc::new(Outbox::default());
    let outcomes = Arc::new(Outcomes::default());
    let notifier = Notifier {
        pool: f.pool.clone(),
        accounts: f.accounts.clone(),
        mail: outbox.clone(),
        audit: outcomes.clone(),
        link_base: "https://qd.example.com".into(),
        per_minute: 6_000,
        labels: quality::owner_labels::Labels::default(),
    };
    assert_eq!(notifier.tick(Utc::now()).await.unwrap(), 1);
    let sent = outbox.0.lock().unwrap().clone();
    assert_eq!(sent.len(), 1, "5001 bounced; 5003 and 5004 not notified");
    let mail = &sent[0];
    assert_eq!(mail.to, "a5002@example.com");
    assert!(mail.subject.contains("Comienza la campaña «Diciembre»"));
    assert_eq!(mail.facts[0].1, "90,0 (ámbar)");
    assert_eq!(mail.facts[2].1, "2", "closed since the start");
    // 5002 was invited at approval and is pending: a fresh activation link
    // that lands on the dashboard filtered to the campaign.
    assert!(mail
        .button
        .1
        .starts_with("https://qd.example.com/activate?next=/bi/superset/dashboard/qd-owners-es/"));
    assert!(format!("{mail:?}").contains("Activar la cuenta"));

    let (_, view) = f.get(STEWARD, &format!("/quality/campaigns/{id}")).await;
    assert_eq!(
        view["deliveries"],
        json!({"queued": 0, "sent": 1, "bounced": 1, "failed": 0, "not_notified": 2})
    );
    assert_eq!(view["sends"], 1);
    let mut outcomes = outcomes.0.lock().unwrap().clone();
    outcomes.sort();
    assert_eq!(
        outcomes,
        [
            (
                "00000000-0000-0000-0000-000000000000".to_string(),
                "sent".to_string()
            ),
            (campaigns_fixture::HAS_ACCOUNT.into(), "bounced".into()),
        ]
    );

    assert_eq!(notifier.tick(Utc::now()).await.unwrap(), 0, "once");
    assert_eq!(outbox.0.lock().unwrap().len(), 1);
}

/// An evaluate's read-back rows (decision 0098, point 8) become each
/// owner's numbers at the dataset's latest cut, an older cut leaving the
/// newer ones; a campaign that notifies after each cut queues that cut
/// once, for later, so its other datasets come in too.
#[tokio::test]
async fn an_evaluated_cut_keeps_the_progress_and_queues_its_notification_once() {
    use quality::campaigns::{notify, progress};

    let f = Fixture::new().await;
    f.directory().await;
    let today = Utc::now().date_naive();
    let mut body = campaign("Cortes");
    body["starts_on"] = json!(today.pred_opt().unwrap().to_string());
    body["ends_on"] = json!(today.succ_opt().unwrap().to_string());
    body["schedule"] =
        json!({"every": "once", "time": "00:00", "timezone": "UTC", "after_cut": true});
    let (_, created) = f.post(EDITOR, "/quality/campaigns", body).await;
    let id = created["id"].as_str().unwrap().to_string();
    f.post(
        STEWARD,
        &format!("/quality/campaigns/{id}/approve"),
        json!({}),
    )
    .await;

    let row = |owner: &str, closed: i64| {
        vec![
            json!(id),
            json!(owner),
            json!(10),
            json!(0.95),
            json!(4),
            json!(closed),
            json!(2),
            json!(0),
        ]
    };
    let cut = |d: &str| d.parse::<chrono::NaiveDate>().unwrap();
    let take = |c: chrono::NaiveDate, rows: Vec<Vec<serde_json::Value>>| {
        let pool = f.pool.clone();
        async move {
            let mut tx = pool.begin().await.unwrap();
            let n = progress::take(&mut tx, "clients", c, "r1", &rows)
                .await
                .unwrap();
            tx.commit().await.unwrap();
            n
        }
    };
    assert_eq!(
        take(cut("2026-11-30"), vec![row("5001", 1), row("5002", 2)]).await,
        2
    );
    assert_eq!(take(cut("2026-12-31"), vec![row("5001", 3)]).await, 1);
    assert_eq!(
        take(cut("2026-10-31"), vec![row("5001", 0)]).await,
        0,
        "older"
    );
    let kept: Vec<(String, i64)> =
        sqlx::query_as("SELECT owner, closed FROM quality.campaign_progress ORDER BY owner")
            .fetch_all(&f.pool)
            .await
            .unwrap();
    assert_eq!(kept, [("5001".to_string(), 3)], "the latest cut's rows");

    let now = Utc::now();
    assert_eq!(
        notify::queue_cut(&f.pool, "clients", cut("2026-12-31"), now)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        notify::queue_cut(&f.pool, "clients", cut("2026-12-31"), now)
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        notify::queue_cut(&f.pool, "companies", cut("2026-12-31"), now)
            .await
            .unwrap(),
        0
    );
    let waiting: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM quality.campaign_deliveries \
         WHERE key = 'cut:2026-12-31' AND state = 'queued' AND next_try > now()",
    )
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(waiting, 2, "the two reachable owners, in half an hour");
}

/// A person linked to a targeted owner (an administrator's override, or
/// a match by e-mail) gets the campaign at their account's address, and
/// nobody is invited for that owner: only owners nobody is linked to
/// are invited, at their directory e-mail (rulings 1, 6 and 7).
#[tokio::test]
async fn a_linked_person_gets_the_mail_at_their_account_and_nobody_is_invited() {
    const LINKED: &str = "00000000-0000-0000-0000-0000000000b2";
    const MATCHED: &str = "00000000-0000-0000-0000-0000000000b3";
    let f = Fixture::new().await;
    f.directory().await;
    f.accounts.others.lock().unwrap().extend([
        ("person@example.com".to_string(), LINKED.to_string()),
        ("p5003@example.com".to_string(), MATCHED.to_string()),
    ]);
    for (account, owner, source) in [(LINKED, "5002", "admin"), (MATCHED, "5003", "email")] {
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
    let today = Utc::now().date_naive();
    let mut body = campaign("Enlazados");
    body["starts_on"] = json!(today.pred_opt().unwrap().to_string());
    body["ends_on"] = json!(today.succ_opt().unwrap().to_string());
    body["schedule"] = json!({"every": "once", "time": "00:00", "timezone": "UTC"});
    let (_, created) = f.post(EDITOR, "/quality/campaigns", body).await;
    let id = created["id"].as_str().unwrap().to_string();
    let (_, preview) = f
        .get(STEWARD, &format!("/quality/campaigns/{id}/approval"))
        .await;
    assert_eq!(
        preview["reachable"], 3,
        "5001 by its account, 5002 and 5003 linked"
    );
    assert_eq!(preview["to_invite"], 0);
    assert_eq!(
        preview["not_notified"],
        json!([{"owner": "5004", "reason": "inactive"}])
    );
    let (status, _) = f
        .post(
            STEWARD,
            &format!("/quality/campaigns/{id}/approve"),
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        f.accounts.invited.lock().unwrap().is_empty(),
        "nobody invited"
    );

    let outbox = Arc::new(Outbox::default());
    let notifier = Notifier {
        pool: f.pool.clone(),
        accounts: f.accounts.clone(),
        mail: outbox.clone(),
        audit: Arc::new(Outcomes::default()),
        link_base: "https://qd.example.com".into(),
        per_minute: 6_000,
        labels: quality::owner_labels::Labels::default(),
    };
    assert_eq!(notifier.tick(Utc::now()).await.unwrap(), 2, "5001 bounced");
    let mut to: Vec<String> = outbox
        .0
        .lock()
        .unwrap()
        .iter()
        .map(|d| d.to.clone())
        .collect();
    to.sort();
    assert_eq!(to, ["p5003@example.com", "person@example.com"]);
    assert!(outbox.0.lock().unwrap().iter().all(|d| d
        .button
        .1
        .starts_with("https://qd.example.com/bi/superset/dashboard/qd-owners-es/")));
}

/// A withdrawn campaign (approved, then withdrawn by a steward) sends none
/// of the e-mails it had queued, each recorded `not_notified` for
/// `withdrawn`, and queues no more. Behind `quality:ApproveRules`, with a
/// reason; a draft is not withdrawn, nor a campaign twice; audited.
#[tokio::test]
async fn a_withdrawn_campaign_sends_nothing_more() {
    let f = Fixture::new().await;
    f.directory().await;
    let today = Utc::now().date_naive();
    let mut body = campaign("Diciembre");
    body["starts_on"] = json!(today.pred_opt().unwrap().to_string());
    body["ends_on"] = json!((today + chrono::Duration::days(10)).to_string());
    body["schedule"] = json!({"every": "daily", "time": "00:00", "timezone": "UTC"});
    let (_, created) = f.post(EDITOR, "/quality/campaigns", body).await;
    let id = created["id"].as_str().unwrap().to_string();
    let withdraw = format!("/quality/campaigns/{id}/withdraw");
    let why = json!({"reason": "Se cambió la meta"});

    let (status, refused) = f.post(STEWARD, &withdraw, why.clone()).await;
    assert_eq!(
        (status, refused["error"].as_str()),
        (StatusCode::CONFLICT, Some("not_approved")),
        "a draft is deleted, not withdrawn"
    );
    let (status, _) = f
        .post(
            STEWARD,
            &format!("/quality/campaigns/{id}/approve"),
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let now = Utc::now();
    assert!(
        quality::campaigns::notify::queue_due(&f.pool, now)
            .await
            .unwrap()
            > 0
    );

    assert_eq!(
        f.post(EDITOR, &withdraw, why.clone()).await.0,
        StatusCode::FORBIDDEN,
        "editing rules is not approving them"
    );
    for blank in [json!({"reason": "  "}), json!({"reason": "x".repeat(501)})] {
        let (status, refused) = f.post(STEWARD, &withdraw, blank).await;
        assert_eq!(
            (status, refused["error"].as_str()),
            (StatusCode::UNPROCESSABLE_ENTITY, Some("reason"))
        );
    }
    let (status, view) = f.post(STEWARD, &withdraw, why.clone()).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["campaign"]["state"], "withdrawn");
    assert_eq!(view["campaign"]["withdrawn_by"], STEWARD);
    assert_eq!(view["campaign"]["withdrawn_reason"], "Se cambió la meta");
    assert!(view["campaign"]["withdrawn_at"].is_string());
    assert_eq!(view["deliveries"]["queued"], 0);
    let withdrawn: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM quality.campaign_deliveries \
         WHERE campaign = $1 AND state = 'not_notified' AND reason = 'withdrawn'",
    )
    .bind(Uuid::parse_str(&id).unwrap())
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert!(withdrawn > 0, "its queued e-mails are not sent");

    let outbox = Arc::new(Outbox::default());
    let notifier = Notifier {
        pool: f.pool.clone(),
        accounts: f.accounts.clone(),
        mail: outbox.clone(),
        audit: Arc::new(Outcomes::default()),
        link_base: "https://qd.example.com".into(),
        per_minute: 6_000,
        labels: quality::owner_labels::Labels::default(),
    };
    assert_eq!(notifier.tick(now).await.unwrap(), 0);
    let tomorrow = now + chrono::Duration::days(1);
    assert_eq!(
        quality::campaigns::notify::queue_due(&f.pool, tomorrow)
            .await
            .unwrap(),
        0,
        "nor tomorrow's digest"
    );
    assert!(outbox.0.lock().unwrap().is_empty());

    let (status, refused) = f.post(STEWARD, &withdraw, why).await;
    assert_eq!(
        (status, refused["error"].as_str()),
        (StatusCode::CONFLICT, Some("not_approved"))
    );
    assert_eq!(
        f.delete(EDITOR, &format!("/quality/campaigns/{id}")).await,
        StatusCode::FORBIDDEN,
        "deleting it is for whoever approves"
    );
    assert!(f.audited().contains(&(
        "quality:ApproveRules".into(),
        format!("campaign/{id}"),
        "Changed".into()
    )));
}

/// A campaign started after its datasets' cuts were evaluated: its start
/// asks a `campaign_progress` job at the newest evaluated cut of each and
/// its e-mail waits for it (the attempt not counted), then leaves with the
/// numbers. A dataset with no evaluated cut, or with numbers already in
/// the campaign, asks nothing.
#[tokio::test]
async fn a_start_after_the_cuts_waits_for_its_numbers() {
    let f = Fixture::new().await;
    f.directory().await;
    sqlx::query(
        "INSERT INTO quality.run_summary (dataset, cut, job_id, records, duration_ms, \
         rules_commit) VALUES ('clients', '2026-11-30', gen_random_uuid(), 10, 1, 'c1'), \
         ('clients', '2026-12-07', gen_random_uuid(), 10, 1, 'c2')",
    )
    .execute(&f.pool)
    .await
    .unwrap();
    let today = Utc::now().date_naive();
    let mut body = campaign("Tarde");
    body["starts_on"] = json!(today.to_string());
    body["ends_on"] = json!(today.succ_opt().unwrap().to_string());
    body["schedule"] = json!({"every": "daily", "time": "00:00", "timezone": "UTC"});
    let (_, created) = f.post(EDITOR, "/quality/campaigns", body).await;
    let id = created["id"].as_str().unwrap().to_string();
    let campaign = Uuid::parse_str(&id).unwrap();
    let (status, _) = f
        .post(
            STEWARD,
            &format!("/quality/campaigns/{id}/approve"),
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    let outbox = Arc::new(Outbox::default());
    let notifier = Notifier {
        pool: f.pool.clone(),
        accounts: f.accounts.clone(),
        mail: outbox.clone(),
        audit: Arc::new(Outcomes::default()),
        link_base: "https://qd.example.com".into(),
        per_minute: 6_000,
        labels: quality::owner_labels::Labels::default(),
    };
    assert_eq!(notifier.tick(Utc::now()).await.unwrap(), 0, "it waits");
    assert!(outbox.0.lock().unwrap().is_empty());
    let jobs: Vec<(String, serde_json::Value)> = sqlx::query_as(
        "SELECT dataset, parameters FROM quality.jobs WHERE kind = 'campaign_progress'",
    )
    .fetch_all(&f.pool)
    .await
    .unwrap();
    assert_eq!(
        jobs,
        [(
            "clients".to_string(),
            json!({"cut": "2026-12-07", "campaign": id})
        )],
        "the newest evaluated cut of its one evaluated dataset"
    );
    let (attempts, later): (i32, bool) = sqlx::query_as(
        "SELECT max(attempts), bool_and(next_try > now()) FROM quality.campaign_deliveries \
         WHERE state = 'queued'",
    )
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(
        (attempts, later),
        (0, true),
        "not an attempt; a minute later"
    );

    // The job done: its rows taken, the job finished.
    let mut tx = f.pool.begin().await.unwrap();
    let rows = vec![vec![
        json!(id),
        json!("5002"),
        json!(10),
        json!(0.9),
        json!(8),
        json!(0),
        json!(8),
        json!(0),
    ]];
    let cut = "2026-12-07".parse().unwrap();
    quality::campaigns::progress::take(&mut tx, "clients", cut, "p1", &rows)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    for sql in [
        "UPDATE quality.jobs SET state = 'done' WHERE kind = 'campaign_progress'",
        "UPDATE quality.campaign_deliveries SET next_try = now()",
    ] {
        sqlx::query(sql).execute(&f.pool).await.unwrap();
    }
    assert_eq!(notifier.tick(Utc::now()).await.unwrap(), 1);
    let sent = outbox.0.lock().unwrap().clone();
    assert_eq!(sent[0].facts[0].1, "90,0 (ámbar)", "with its numbers");

    // A second start (none comes, but the call is safe): numbers are in.
    let stored = quality::campaigns::store::get(&f.pool, campaign)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        quality::campaigns::notify::progress_at_start(&f.pool, &stored)
            .await
            .unwrap(),
        0
    );
}

/// An owner's code delegated to another person (the ruling of
/// 2026-12-07): the delegate gets a copy of the owner's e-mail, saying
/// whose numbers they are, audited under the delegate; a revoked
/// delegation sends none.
#[tokio::test]
async fn a_delegate_gets_a_copy_of_the_owners_mail() {
    const DELEGATE: &str = "00000000-0000-0000-0000-0000000000d1";
    let f = Fixture::new().await;
    f.directory().await;
    f.accounts
        .others
        .lock()
        .unwrap()
        .push(("delegate@example.com".into(), DELEGATE.into()));
    let today = Utc::now().date_naive();
    for (owner, revoked) in [("5002", false), ("5003", true)] {
        sqlx::query(
            "INSERT INTO quality.owner_delegations (owner, delegate, until, reason, \
             created_by, revoked_by, revoked_at) VALUES ($1, $2, $3, 'vacaciones', 'admin', \
             $4, CASE WHEN $4 IS NULL THEN NULL ELSE now() END)",
        )
        .bind(owner)
        .bind(DELEGATE)
        .bind(today)
        .bind(revoked.then_some("admin"))
        .execute(&f.pool)
        .await
        .unwrap();
    }
    let mut body = campaign("Delegada");
    body["starts_on"] = json!(today.pred_opt().unwrap().to_string());
    body["ends_on"] = json!(today.succ_opt().unwrap().to_string());
    body["schedule"] = json!({"every": "daily", "time": "00:00", "timezone": "UTC"});
    let (_, created) = f.post(EDITOR, "/quality/campaigns", body).await;
    let id = created["id"].as_str().unwrap().to_string();
    f.post(
        STEWARD,
        &format!("/quality/campaigns/{id}/approve"),
        json!({}),
    )
    .await;

    let outbox = Arc::new(Outbox::default());
    let outcomes = Arc::new(Outcomes::default());
    let notifier = Notifier {
        pool: f.pool.clone(),
        accounts: f.accounts.clone(),
        mail: outbox.clone(),
        audit: outcomes.clone(),
        link_base: "https://qd.example.com".into(),
        per_minute: 6_000,
        labels: quality::owner_labels::Labels::default(),
    };
    notifier.tick(Utc::now()).await.unwrap();
    let sent = outbox.0.lock().unwrap().clone();
    let to: Vec<&str> = sent.iter().map(|d| d.to.as_str()).collect();
    assert_eq!(to, ["a5002@example.com", "delegate@example.com"]);
    let copy = &sent[1];
    assert!(
        copy.paragraphs[1].contains("el responsable 5002 delegó a esta cuenta"),
        "{copy:?}"
    );
    assert!(copy
        .button
        .1
        .starts_with("https://qd.example.com/bi/superset/dashboard/"));
    assert!(outcomes
        .0
        .lock()
        .unwrap()
        .contains(&(DELEGATE.to_string(), "sent".to_string())));
}

/// A test campaign deleted (the ruling of 2026-12-07: deleting is part of a
/// campaign's cycle): an approved one only once withdrawn, by whoever
/// approves; with it go its sends, deliveries and numbers, and a job per
/// dataset removes its numbers from gold.
#[tokio::test]
async fn a_withdrawn_campaign_is_deleted_with_all_it_kept() {
    let f = Fixture::new().await;
    f.directory().await;
    let today = Utc::now().date_naive();
    let mut body = campaign("Prueba");
    body["starts_on"] = json!(today.pred_opt().unwrap().to_string());
    body["ends_on"] = json!(today.succ_opt().unwrap().to_string());
    body["schedule"] = json!({"every": "daily", "time": "00:00", "timezone": "UTC"});
    let (_, created) = f.post(EDITOR, "/quality/campaigns", body).await;
    let id = created["id"].as_str().unwrap().to_string();
    let uri = format!("/quality/campaigns/{id}");
    f.post(STEWARD, &format!("{uri}/approve"), json!({})).await;
    quality::campaigns::notify::queue_due(&f.pool, Utc::now())
        .await
        .unwrap();

    assert_eq!(
        f.delete(STEWARD, &uri).await,
        StatusCode::CONFLICT,
        "withdrawn first"
    );
    f.post(
        STEWARD,
        &format!("{uri}/withdraw"),
        json!({"reason": "prueba"}),
    )
    .await;
    assert_eq!(
        f.delete(EDITOR, &uri).await,
        StatusCode::FORBIDDEN,
        "editing rules is not approving them"
    );
    assert_eq!(f.delete(STEWARD, &uri).await, StatusCode::NO_CONTENT);
    assert_eq!(f.get(STEWARD, &uri).await.0, StatusCode::NOT_FOUND);
    let left: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM quality.campaign_sends) \
         + (SELECT count(*) FROM quality.campaign_deliveries)",
    )
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(left, 0);
    let jobs: Vec<(String, serde_json::Value)> = sqlx::query_as(
        "SELECT dataset, parameters FROM quality.jobs WHERE kind = 'campaign_progress'",
    )
    .fetch_all(&f.pool)
    .await
    .unwrap();
    assert_eq!(jobs, [("clients".to_string(), json!({"forget": id}))]);
    assert_eq!(f.delete(STEWARD, &uri).await, StatusCode::NOT_FOUND);
}

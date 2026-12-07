//! Campaigns in Rules (decision 0098, point 8 and rulings 5 to 7) on an
//! ephemeral PostgreSQL: a draft made, changed and deleted behind
//! `quality:EditRules` on each of its datasets, approved once behind
//! `quality:ApproveRules`, never changed after; what approving would do
//! (whom it notifies, whom it cannot and why, the accounts it invites);
//! everything audited. Synthetic rows only.

mod campaigns_fixture;

use axum::http::StatusCode;
use campaigns_fixture::{campaign, Fixture, EDITOR, NOBODY, OUTSIDER, STEWARD};
use serde_json::json;

#[tokio::test]
async fn a_draft_is_made_changed_and_deleted_by_whoever_edits_its_rules() {
    let f = Fixture::new().await;
    let (status, body) = f
        .post(NOBODY, "/quality/campaigns", campaign("Diciembre"))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = f
        .post(EDITOR, "/quality/campaigns", campaign("  Diciembre "))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["name"], "Diciembre");
    assert_eq!(body["state"], "draft");
    assert_eq!(body["schedule"]["every"], "weekly");
    let id = body["id"].as_str().unwrap().to_string();
    let path = format!("/quality/campaigns/{id}");

    let (status, body) = f
        .post(EDITOR, "/quality/campaigns", campaign("DICIEMBRE"))
        .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::CONFLICT, Some("name_taken"))
    );
    let mut bad = campaign("Otra");
    bad["goal"] = json!({"kind": "close_percent", "target": 0});
    let (status, body) = f.post(EDITOR, "/quality/campaigns", bad).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("goal"))
    );

    let mut changed = campaign("Diciembre");
    changed["goal"] = json!({"kind": "score_at_least", "target": 95});
    changed["name_en"] = json!(" December ");
    let (status, body) = f.put(EDITOR, &path, changed).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["goal"]["kind"], "score_at_least");
    assert_eq!(body["name_en"], "December", "kept, trimmed");
    let (status, body) = f.get(EDITOR, "/quality/campaigns").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["campaigns"].as_array().unwrap().len(), 1);
    assert_eq!(body["campaigns"][0]["name_en"], "December");
    // Whoever views other datasets' rules only does not see it listed,
    // as its detail refuses them.
    let (status, body) = f.get(OUTSIDER, "/quality/campaigns").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["campaigns"], json!([]));
    assert_eq!(f.get(OUTSIDER, &path).await.0, StatusCode::FORBIDDEN);

    assert_eq!(f.delete(EDITOR, &path).await, StatusCode::NO_CONTENT);
    assert_eq!(f.get(EDITOR, &path).await.0, StatusCode::NOT_FOUND);
    assert_eq!(
        f.audited(),
        [
            (
                "quality:EditRules".to_string(),
                format!("campaign/{id}"),
                "Created".to_string()
            ),
            (
                "quality:EditRules".into(),
                format!("campaign/{id}"),
                "Changed".into()
            ),
            (
                "quality:EditRules".into(),
                format!("campaign/{id}"),
                "Deleted".into()
            ),
        ]
    );
}

#[tokio::test]
async fn a_steward_sees_what_approving_does_then_approves_it_once() {
    let f = Fixture::new().await;
    f.directory().await;
    let (_, body) = f
        .post(EDITOR, "/quality/campaigns", campaign("Diciembre"))
        .await;
    let id = body["id"].as_str().unwrap().to_string();
    let path = format!("/quality/campaigns/{id}");

    let (status, preview) = f.get(EDITOR, &format!("{path}/approval")).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    // 5001 has an account; 5002 has none; 5003 has no e-mail; 5004 is
    // inactive.
    assert_eq!(preview["advisors"], 4);
    assert_eq!(preview["reachable"], 2);
    assert_eq!(preview["to_invite"], 1);
    // R1 (`auto`); R2 is `campaign: false`.
    assert_eq!(preview["rules"], 1);
    assert_eq!(
        preview["not_notified"],
        json!([{"advisor": "5003", "reason": "no_email"}, {"advisor": "5004", "reason": "inactive"}])
    );

    let approve = format!("{path}/approve");
    assert_eq!(
        f.post(EDITOR, &approve, json!({})).await.0,
        StatusCode::FORBIDDEN
    );
    f.accounts.set_mail(false);
    let (status, body) = f.post(STEWARD, &approve, json!({})).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::CONFLICT, Some("mail_unavailable"))
    );
    f.accounts.set_mail(true);
    let (status, view) = f.post(STEWARD, &approve, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["campaign"]["state"], "approved");
    assert_eq!(view["campaign"]["approved_by"], STEWARD);
    assert_eq!(view["not_notified"].as_array().unwrap().len(), 2);
    assert_eq!(view["deliveries"]["sent"], 0);
    // 5002 alone: 5001 has an account, 5003 no e-mail, 5004 is inactive.
    assert_eq!(view["invited"], 1);
    assert_eq!(*f.accounts.invited.lock().unwrap(), ["a5002@example.com"]);

    let (status, body) = f.post(STEWARD, &approve, json!({})).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::CONFLICT, Some("not_draft"))
    );
    let (status, _) = f.put(EDITOR, &path, campaign("Diciembre")).await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "an approved campaign never changes"
    );
    // An approved campaign is deleted only by whoever approves, once
    // withdrawn.
    assert_eq!(f.delete(EDITOR, &path).await, StatusCode::FORBIDDEN);
    assert_eq!(f.delete(STEWARD, &path).await, StatusCode::CONFLICT);
    let audited = f.audited();
    assert!(audited.contains(&(
        "quality:ApproveRules".into(),
        format!("campaign/{id}"),
        "Approved".into()
    )));
    let invitation = format!("campaign/{id}/invitation/00000000-0000-0000-0000-000000000000");
    assert!(audited.contains(&("quality:ApproveRules".into(), invitation, "Created".into())));
}

#[tokio::test]
async fn a_campaign_following_no_rule_is_not_approved() {
    let f = Fixture::new().await;
    f.directory().await;
    // Its one followed rule is of completeness; validity has none.
    let mut body = campaign("Validez");
    body["rules"] = json!({"kind": "marked", "dimensions": ["validity"]});
    let (_, out) = f.post(EDITOR, "/quality/campaigns", body).await;
    let path = format!("/quality/campaigns/{}", out["id"].as_str().unwrap());
    let (_, preview) = f.get(EDITOR, &format!("{path}/approval")).await;
    assert_eq!(preview["rules"], 0);
    let (status, body) = f.post(STEWARD, &format!("{path}/approve"), json!({})).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::CONFLICT, Some("no_followed_rules"))
    );
}

#[tokio::test]
async fn whoever_edits_rules_chooses_advisors_from_the_directory_without_their_emails() {
    let f = Fixture::new().await;
    f.directory().await;
    let (status, body) = f.get(EDITOR, "/quality/campaign-advisors").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // 5004 is inactive.
    assert_eq!(body["offices"], json!([{"office": "101", "advisors": 3}]));
    assert_eq!(body["advisors"].as_array().unwrap().len(), 4);
    assert_eq!(
        body["advisors"][3],
        json!({"code": "5004", "office": "101", "active": false})
    );
    assert!(!body.to_string().contains('@'), "never an e-mail");
    assert_eq!(
        f.get(NOBODY, "/quality/campaign-advisors").await.0,
        StatusCode::FORBIDDEN
    );
}

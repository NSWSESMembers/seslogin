//! A kiosk's offline alert settings over GraphQL: `Session.offlineAlert`,
//! `Location.usersWithAccess` and `updateSessionOfflineAlert`. Who may see them (a
//! unit's Admins, never its kiosks or Read only users), which thresholds a kiosk may be
//! given (from the environment it last reported), and who may be chosen.

mod common;

use std::sync::Arc;

use async_graphql::Request;

use common::{FakeDb, fake_app, seed_location, seed_super_user, seed_user};
use seslogin::app::MyApp;
use seslogin::auth::AuthInfo;
use seslogin::client_info::ClientInfo;
use seslogin::db;
use seslogin::graphql;
use seslogin::mockmail;
use seslogin::mockqueue;
use seslogin::mockrealtime;

type TestApp = MyApp<FakeDb, mockqueue::Handler, mockmail::Handler, mockrealtime::Handler>;

fn webauthn() -> Arc<webauthn_rs::prelude::Webauthn> {
    Arc::new(
        webauthn_rs::prelude::WebauthnBuilder::new(
            "localhost",
            &url::Url::parse("http://localhost:5173").unwrap(),
        )
        .unwrap()
        .rp_name("seslogin-test")
        .build()
        .unwrap(),
    )
}

fn user(admin: &[&str], read_only: &[&str]) -> AuthInfo {
    AuthInfo::User {
        id: "caller".to_string(),
        is_super: false,
        location_grants: admin.iter().map(|s| s.to_string()).collect(),
        location_read_only_grants: read_only.iter().map(|s| s.to_string()).collect(),
        token_id: None,
        grant_id: None,
    }
}

fn kiosk_auth() -> AuthInfo {
    AuthInfo::Session {
        id: "k1".to_string(),
        location: "loc-a".to_string(),
    }
}

fn grant(app: &TestApp, id: &str, admin: &[&str], read_only: &[&str]) {
    let mut users = app.db.users.lock().unwrap();
    let u = users.get_mut(id).unwrap();
    u.location_grants = admin.iter().map(|s| s.to_string()).collect();
    u.location_read_only_grants = read_only.iter().map(|s| s.to_string()).collect();
}

/// Unit A with kiosk `k1` reporting `env`, and users: `admin` (Admin at A), `viewer`
/// (Read only at A), `other` (Admin at B only), `off` (disabled, Admin at A) and
/// `root` (super user, no role at A).
fn app_with_kiosk(env: Option<&str>) -> Arc<TestApp> {
    let app = fake_app();
    seed_location(&app, "loc-a", "Unit A");
    seed_location(&app, "loc-b", "Unit B");
    for id in ["admin", "viewer", "other"] {
        seed_user(&app, id, true);
    }
    seed_user(&app, "off", false);
    seed_super_user(&app, "root", true);
    grant(&app, "admin", &["loc-a"], &[]);
    grant(&app, "viewer", &[], &["loc-a"]);
    grant(&app, "other", &["loc-b"], &[]);
    grant(&app, "off", &["loc-a"], &[]);
    app.db.sessions.lock().unwrap().insert(
        "k1".to_string(),
        db::Session {
            id: "k1".to_string(),
            name: "Front desk".to_string(),
            location_id: "loc-a".to_string(),
            active: true,
            last_contact: Some(1),
            client_version: None,
            client_info: env.map(|env| ClientInfo {
                env: Some(env.to_string()),
                ..Default::default()
            }),
            client_info_updated_at: None,
            config: serde_json::Map::new(),
            healthcheck_url: None,
            key_fingerprint: Some("fp".to_string()),
            key_expires_at: Some(u64::MAX),
            key_released_at: None,
            retired_at: None,
            version: 1,
            offline_alert: Default::default(),
            created_at: Some(0),
            updated_at: Some(0),
        },
    );
    Arc::new(app)
}

async fn run(app: &Arc<TestApp>, auth: AuthInfo, query: &str) -> async_graphql::Response {
    let schema = graphql::build_schema(app.clone(), webauthn());
    let request = Request::new(query)
        .data(auth)
        .data(app.clone())
        .data(graphql::get_dataloader(app.clone()));
    schema.execute(request).await
}

fn json(response: &async_graphql::Response) -> serde_json::Value {
    assert!(response.errors.is_empty(), "{:?}", response.errors);
    response.data.clone().into_json().unwrap()
}

fn error(response: &async_graphql::Response) -> String {
    response
        .errors
        .first()
        .unwrap_or_else(|| panic!("expected an error, got {:?}", response.data))
        .message
        .clone()
}

const READ: &str = r#"{ session(id: "k1") { offlineAlert {
    enabled afterSeconds effectiveAfterSeconds thresholdOptions
    recipients { userId email qualifies } } } }"#;

fn update(enabled: bool, after: &str, ids: &[&str]) -> String {
    let ids: Vec<String> = ids.iter().map(|id| format!("{id:?}")).collect();
    format!(
        r#"mutation {{ updateSessionOfflineAlert(id: "k1", enabled: {enabled}, afterSeconds: {after}, userIds: [{}]) {{ offlineAlert {{ enabled afterSeconds recipients {{ userId }} }} }} }}"#,
        ids.join(", ")
    )
}

fn stored(app: &TestApp) -> db::OfflineAlert {
    app.db.sessions.lock().unwrap()["k1"].offline_alert.clone()
}

#[tokio::test]
async fn admins_see_the_settings_and_kiosks_and_read_only_users_do_not() {
    let app = app_with_kiosk(None);
    let data = json(&run(&app, user(&["loc-a"], &[]), READ).await);
    assert_eq!(
        data["session"]["offlineAlert"],
        serde_json::json!({
            "enabled": false,
            "afterSeconds": null,
            "effectiveAfterSeconds": 1800,
            "thresholdOptions": [1800, 3600, 14400, 86400],
            "recipients": [],
        })
    );

    for auth in [kiosk_auth(), user(&[], &["loc-a"])] {
        let data = json(&run(&app, auth, READ).await);
        assert_eq!(data["session"]["offlineAlert"], serde_json::Value::Null);
    }
}

#[tokio::test]
async fn preprod_kiosks_may_have_15_minutes_and_prod_kiosks_may_not() {
    let app = app_with_kiosk(Some("preprod"));
    let admin = user(&["loc-a"], &[]);
    json(&run(&app, admin.clone(), &update(true, "900", &["admin"])).await);
    assert_eq!(stored(&app).after_secs, Some(900));

    let app = app_with_kiosk(Some("prod"));
    let response = run(&app, admin.clone(), &update(true, "900", &["admin"])).await;
    assert!(error(&response).contains("30 minutes, 1 hour, 4 hours, 24 hours"));
    assert_eq!(stored(&app), db::OfflineAlert::default());

    // Not reported counts as prod.
    let app = app_with_kiosk(None);
    let response = run(&app, admin, &update(true, "900", &["admin"])).await;
    assert!(error(&response).starts_with("Offline for must be one of"));
}

#[tokio::test]
async fn a_kiosk_moved_to_prod_reports_its_raised_threshold() {
    let app = app_with_kiosk(Some("preprod"));
    json(
        &run(
            &app,
            user(&["loc-a"], &[]),
            &update(true, "900", &["admin"]),
        )
        .await,
    );
    app.db
        .sessions
        .lock()
        .unwrap()
        .get_mut("k1")
        .unwrap()
        .client_info = None;
    let data = json(&run(&app, user(&["loc-a"], &[]), READ).await);
    assert_eq!(data["session"]["offlineAlert"]["afterSeconds"], 900);
    assert_eq!(
        data["session"]["offlineAlert"]["effectiveAfterSeconds"],
        1800
    );
}

#[tokio::test]
async fn only_enabled_users_with_a_role_at_the_unit_can_be_chosen() {
    let app = app_with_kiosk(None);
    let admin = user(&["loc-a"], &[]);
    let data = json(
        &run(
            &app,
            admin.clone(),
            &update(true, "null", &["viewer", "admin", "admin"]),
        )
        .await,
    );
    assert_eq!(
        data["updateSessionOfflineAlert"]["offlineAlert"]["recipients"],
        serde_json::json!([{ "userId": "admin" }, { "userId": "viewer" }])
    );

    for outsider in ["other", "off", "root", "nobody"] {
        let response = run(&app, admin.clone(), &update(true, "null", &[outsider])).await;
        assert!(
            error(&response).starts_with("Only enabled users with access"),
            "{outsider}"
        );
    }
    assert_eq!(stored(&app).user_ids, vec!["admin", "viewer"]);

    let response = run(&app, admin, &update(true, "null", &[])).await;
    assert_eq!(error(&response), "Choose at least one person to email");
}

#[tokio::test]
async fn someone_who_lost_access_is_flagged_and_kept_until_removed() {
    let app = app_with_kiosk(None);
    let admin = user(&["loc-a"], &[]);
    json(
        &run(
            &app,
            admin.clone(),
            &update(true, "3600", &["admin", "viewer"]),
        )
        .await,
    );
    grant(&app, "viewer", &[], &[]);

    let data = json(&run(&app, admin.clone(), READ).await);
    assert_eq!(
        data["session"]["offlineAlert"]["recipients"],
        serde_json::json!([
            { "userId": "admin", "email": "admin@example.com", "qualifies": true },
            { "userId": "viewer", "email": "viewer@example.com", "qualifies": false },
        ])
    );

    // Saving another change doesn't force them out...
    json(
        &run(
            &app,
            admin.clone(),
            &update(false, "3600", &["admin", "viewer"]),
        )
        .await,
    );
    assert!(!stored(&app).enabled);
    // ...but once removed they can't be added back.
    json(&run(&app, admin.clone(), &update(false, "3600", &["admin"])).await);
    let response = run(&app, admin, &update(false, "3600", &["admin", "viewer"])).await;
    assert!(error(&response).starts_with("Only enabled users with access"));
}

#[tokio::test]
async fn only_the_units_admins_can_change_them() {
    let app = app_with_kiosk(None);
    for auth in [user(&[], &["loc-a"]), user(&["loc-b"], &[]), kiosk_auth()] {
        let response = run(&app, auth, &update(true, "null", &["admin"])).await;
        assert!(!response.errors.is_empty());
    }
    assert_eq!(stored(&app), db::OfflineAlert::default());
}

#[tokio::test]
async fn users_with_access_lists_the_units_enabled_users_for_its_admins() {
    let app = app_with_kiosk(None);
    let query = r#"{ location(id: "loc-a") { usersWithAccess { id email role } } }"#;
    let data = json(&run(&app, user(&["loc-a"], &[]), query).await);
    assert_eq!(
        data["location"]["usersWithAccess"],
        serde_json::json!([
            { "id": "admin", "email": "admin@example.com", "role": "ADMIN" },
            { "id": "viewer", "email": "viewer@example.com", "role": "READ_ONLY" },
        ])
    );

    let response = run(&app, user(&[], &["loc-a"]), query).await;
    assert!(!response.errors.is_empty());
    let response = run(&app, kiosk_auth(), query).await;
    assert!(!response.errors.is_empty());
}

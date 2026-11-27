//! The session mutations tell the affected kiosk over its own session channel:
//! `updateSession` publishes `session.updated` with the session's new name, config
//! and version; `deleteSession`, and `bindKioskDevice` releasing a key from the
//! session that held it, publish `session.changed` so the kiosk refetches.
//!
//! Uses the shared `FakeDb` (`tests/common/mod.rs`) and runs real GraphQL documents
//! through `graphql::build_schema`, reading what was published back off
//! `mockrealtime`.

mod common;

use std::sync::Arc;

use async_graphql::Request;

use common::{FakeDb, fake_app, seed_location, seed_user};
use seslogin::app::MyApp;
use seslogin::auth::AuthInfo;
use seslogin::db;
use seslogin::graphql;
use seslogin::mockmail;
use seslogin::mockqueue;
use seslogin::mockrealtime::{self, Event};
use seslogin::realtime::{SessionChanged, SessionUpdated};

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

fn auth(admin: &[&str], read_only: &[&str]) -> AuthInfo {
    AuthInfo::User {
        id: "caller".to_string(),
        is_super: false,
        location_grants: admin.iter().map(|s| s.to_string()).collect(),
        location_read_only_grants: read_only.iter().map(|s| s.to_string()).collect(),
        token_id: None,
        grant_id: None,
    }
}

fn session(id: &str, location_id: &str, key_fingerprint: Option<&str>) -> db::Session {
    db::Session {
        id: id.to_string(),
        name: "Front desk".to_string(),
        location_id: location_id.to_string(),
        active: true,
        last_contact: None,
        client_version: None,
        client_info: None,
        client_info_updated_at: None,
        config: serde_json::Map::new(),
        healthcheck_url: None,
        public_key: key_fingerprint.map(|_| "pk".to_string()),
        key_fingerprint: key_fingerprint.map(str::to_string),
        key_expires_at: key_fingerprint.map(|_| u64::MAX),
        key_released_at: None,
        retired_at: None,
        version: 1,
        created_at: Some(0),
        updated_at: Some(0),
    }
}

fn app_with_session() -> Arc<TestApp> {
    let app = fake_app();
    seed_location(&app, "loc-a", "Unit A");
    seed_location(&app, "loc-b", "Unit B");
    seed_user(&app, "caller", true);
    app.db
        .sessions
        .lock()
        .unwrap()
        .insert("sess-1".to_string(), session("sess-1", "loc-a", None));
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

/// `bindKioskDevice` setting the device up as a new kiosk at `location_id`.
fn bind_new(fingerprint: &str, key_version: u64, location_id: &str) -> String {
    format!(
        r#"mutation {{ bindKioskDevice(keyFingerprint: "{fingerprint}", expectedKeyVersion: {key_version}, target: {{ new: {{ locationId: "{location_id}", name: "New" }} }}) {{ id }} }}"#
    )
}

/// `bindKioskDevice` moving kiosk `id`, at `version`, to the device.
fn bind_existing(fingerprint: &str, key_version: u64, id: &str, version: u64) -> String {
    format!(
        r#"mutation {{ bindKioskDevice(keyFingerprint: "{fingerprint}", expectedKeyVersion: {key_version}, target: {{ existing: {{ id: "{id}", expectedVersion: {version} }} }}) {{ id name keyFingerprint }} }}"#
    )
}

#[tokio::test]
async fn update_session_publishes_the_new_name_config_and_version() {
    let app = app_with_session();
    let response = run(
        &app,
        auth(&["loc-a"], &[]),
        r#"mutation { updateSession(id: "sess-1", name: "Back door", config: "{\"theme\":\"dark\"}") { version } }"#,
    )
    .await;
    assert_eq!(json(&response)["updateSession"]["version"], 2);

    let mut config = serde_json::Map::new();
    config.insert("theme".to_string(), serde_json::json!("dark"));
    assert_eq!(
        app.realtime.published(),
        vec![Event::SessionUpdated {
            channel: "kiosk:test:session:sess-1".to_string(),
            event: SessionUpdated {
                session_id: "sess-1".to_string(),
                version: 2,
                name: "Back door".to_string(),
                config,
            },
        }]
    );
}

#[tokio::test]
async fn an_oversized_config_is_sent_as_a_refetch_instead() {
    let app = app_with_session();
    let big = "x".repeat(70 * 1024);
    let query = format!(
        r#"mutation {{ updateSession(id: "sess-1", name: "K", config: "{{\"big\":\"{big}\"}}") {{ version }} }}"#
    );
    json(&run(&app, auth(&["loc-a"], &[]), &query).await);
    assert_eq!(
        app.realtime.published(),
        vec![Event::SessionChanged {
            channel: "kiosk:test:session:sess-1".to_string(),
            event: SessionChanged {
                session_id: "sess-1".to_string(),
                version: 2,
            },
        }]
    );
}

#[tokio::test]
async fn a_refused_update_publishes_nothing() {
    let app = app_with_session();
    let response = run(
        &app,
        auth(&[], &["loc-a"]),
        r#"mutation { updateSession(id: "sess-1", name: "K") { version } }"#,
    )
    .await;
    assert!(!response.errors.is_empty());
    assert!(app.realtime.published().is_empty());
}

#[tokio::test]
async fn delete_session_tells_its_kiosk_to_refetch() {
    let app = app_with_session();
    json(
        &run(
            &app,
            auth(&["loc-a"], &[]),
            r#"mutation { deleteSession(id: "sess-1") }"#,
        )
        .await,
    );
    assert_eq!(
        app.realtime.published(),
        vec![Event::SessionChanged {
            channel: "kiosk:test:session:sess-1".to_string(),
            event: SessionChanged {
                session_id: "sess-1".to_string(),
                version: 2,
            },
        }]
    );
}

/// The status-dialog "Re-enroll this kiosk" case: a key-mode kiosk running as
/// `sess-old` shows its QR, and an admin enrolls it as a new session elsewhere. The
/// old session is told to refetch only after the new one exists, so the kiosk's
/// refetch resolves its key to the new session instead of finding no session at all.
#[tokio::test]
async fn re_enrolling_a_live_kiosk_tells_its_old_session_to_refetch() {
    let app = app_with_session();
    app.db.sessions.lock().unwrap().insert(
        "sess-old".to_string(),
        session("sess-old", "loc-a", Some("fp1")),
    );
    app.db.bind_key_row("fp1", "sess-old");
    app.db.device_asking("fp1", "pk");

    let response = run(&app, auth(&["loc-b"], &[]), &bind_new("fp1", 1, "loc-b")).await;
    let new_id = json(&response)["bindKioskDevice"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_ne!(new_id, "sess-old");

    let published = app.realtime.published();
    assert_eq!(published.len(), 2, "{published:?}");
    assert!(
        matches!(&published[0], Event::EnrollmentCompleted { channel, .. } if channel == "kiosk-enroll:test:fp1"),
        "{published:?}"
    );
    assert_eq!(
        published[1],
        Event::SessionChanged {
            channel: "kiosk:test:session:sess-old".to_string(),
            event: SessionChanged {
                session_id: "sess-old".to_string(),
                version: 2,
            },
        }
    );
}

/// A kiosk whose computer lost its key shows a QR code with a new one, and was also enrolled by mistake as a
/// new session. Replacing moves the new key onto the original kiosk, keeping it, and releases the mistake.
#[tokio::test]
async fn replacing_a_kiosks_device_moves_the_new_key_onto_it() {
    let app = app_with_session();
    app.db.sessions.lock().unwrap().extend([
        (
            "sess-old".to_string(),
            session("sess-old", "loc-a", Some("fp-old")),
        ),
        (
            "sess-dup".to_string(),
            session("sess-dup", "loc-a", Some("fp-new")),
        ),
    ]);
    app.db.bind_key_row("fp-old", "sess-old");
    app.db.bind_key_row("fp-new", "sess-dup");
    app.db.device_asking("fp-new", "pk-fp-new");

    let response = run(
        &app,
        auth(&["loc-a"], &[]),
        &bind_existing("fp-new", 1, "sess-old", 1),
    )
    .await;
    assert_eq!(
        json(&response)["bindKioskDevice"],
        serde_json::json!({"id": "sess-old", "name": "Front desk", "keyFingerprint": "fp-new"})
    );

    let sessions = app.db.sessions.lock().unwrap();
    assert_eq!(
        sessions["sess-old"].public_key.as_deref(),
        Some("pk-fp-new")
    );
    assert_eq!(sessions["sess-dup"].key_fingerprint, None);
    assert!(sessions["sess-dup"].key_released_at.is_some());
    drop(sessions);

    let channels: Vec<String> =
        app.realtime
            .published()
            .iter()
            .map(|e| match e {
                Event::EnrollmentCompleted { channel, .. }
                | Event::SessionChanged { channel, .. } => channel.clone(),
                other => panic!("unexpected {other:?}"),
            })
            .collect();
    assert_eq!(
        channels,
        vec![
            "kiosk-enroll:test:fp-new",
            "kiosk:test:session:sess-dup",
            "kiosk:test:session:sess-old",
        ]
    );
}

#[tokio::test]
async fn replacing_a_kiosks_device_needs_admin_at_its_location() {
    let app = app_with_session();
    app.db.sessions.lock().unwrap().insert(
        "sess-old".to_string(),
        session("sess-old", "loc-a", Some("fp-old")),
    );
    app.db.bind_key_row("fp-old", "sess-old");
    // The device is asking, so what refuses the caller is their access.
    app.db.device_asking("fp-new", "pk-new");

    for caller in [auth(&["loc-b"], &[]), auth(&[], &["loc-a"])] {
        let response = run(&app, caller, &bind_existing("fp-new", 0, "sess-old", 1)).await;
        assert!(!response.errors.is_empty());
    }
    assert_eq!(
        app.db.sessions.lock().unwrap()["sess-old"]
            .key_fingerprint
            .as_deref(),
        Some("fp-old")
    );
}

/// Two admins scan the same QR code: one moves a kiosk to the device, the other sets it up as new. The first uses up
/// the device's request in its `kiosk_key` row, so the second is refused even at the key's new version, and the key
/// never ends up on two kiosks.
#[tokio::test]
async fn only_one_enrolment_of_a_device_succeeds() {
    let app = app_with_session();
    app.db.sessions.lock().unwrap().insert(
        "sess-old".to_string(),
        session("sess-old", "loc-a", Some("fp-old")),
    );
    app.db.bind_key_row("fp-old", "sess-old");
    app.db.device_asking("fp-new", "pk-new");

    let replaced = run(
        &app,
        auth(&["loc-a"], &[]),
        &bind_existing("fp-new", 0, "sess-old", 1),
    )
    .await;
    json(&replaced);
    let enrolled = run(&app, auth(&["loc-a"], &[]), &bind_new("fp-new", 1, "loc-a")).await;
    assert!(!enrolled.errors.is_empty());

    let holders: Vec<String> = app
        .db
        .sessions
        .lock()
        .unwrap()
        .values()
        .filter(|s| s.key_fingerprint.as_deref() == Some("fp-new"))
        .map(|s| s.id.clone())
        .collect();
    assert_eq!(holders, vec!["sess-old".to_string()]);
}

/// The admin chose the kiosk at one version and it changed before they confirmed (eg it came back online and was
/// renamed, or someone else replaced it): refused, and nothing is written, so the device can still be set up.
#[tokio::test]
async fn replacing_a_kiosk_that_changed_since_it_was_chosen_is_refused() {
    let app = app_with_session();
    app.db.sessions.lock().unwrap().extend([
        (
            "sess-old".to_string(),
            db::Session {
                version: 2,
                ..session("sess-old", "loc-a", Some("fp-old"))
            },
        ),
        (
            "sess-dup".to_string(),
            session("sess-dup", "loc-a", Some("fp-new")),
        ),
    ]);
    app.db.bind_key_row("fp-old", "sess-old");
    app.db.bind_key_row("fp-new", "sess-dup");
    app.db.device_asking("fp-new", "pk-new");

    let response = run(
        &app,
        auth(&["loc-a"], &[]),
        &bind_existing("fp-new", 1, "sess-old", 1),
    )
    .await;
    assert!(
        response.errors[0].message.contains("changed since"),
        "{:?}",
        response.errors
    );

    {
        let sessions = app.db.sessions.lock().unwrap();
        assert_eq!(
            sessions["sess-old"].key_fingerprint.as_deref(),
            Some("fp-old")
        );
        assert_eq!(
            sessions["sess-dup"].key_fingerprint.as_deref(),
            Some("fp-new")
        );
    }
    let request = app.db.kiosk_keys.lock().unwrap()["fp-new"].clone();
    assert_eq!(request.session_id.as_deref(), Some("sess-dup"));
    assert!(request.is_requested(seslogin::clock::now_sec()));
    assert!(app.realtime.published().is_empty());
}

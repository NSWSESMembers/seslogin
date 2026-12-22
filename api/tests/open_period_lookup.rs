//! `db::open_period_at`, the "is this member signed in here?" lookup behind
//! `scanRegister2`, `selfSignInStatus` and `selfSignIn`: it must read the unit's open
//! periods, however many there are, and never the member's history.
//!
//! Uses the shared `FakeDb` (`tests/common/mod.rs`) and, for the callers, runs real
//! GraphQL documents through `graphql::build_schema`.

mod common;

use std::sync::Arc;

use async_graphql::Request;

use common::{FakeDb, fake_app, seed_location, seed_period, seed_person};
use seslogin::app::MyApp;
use seslogin::auth::AuthInfo;
use seslogin::db;
use seslogin::graphql;
use seslogin::mockdb;
use seslogin::mockmail;
use seslogin::mockqueue;
use seslogin::mockrealtime;

type TestApp = MyApp<FakeDb, mockqueue::Handler, mockmail::Handler, mockrealtime::Handler>;

const T0: u64 = 1_760_000_000;
const STATUS: &str = "{ selfSignInStatus { openPeriod { id } } }";
const SIGN_IN: &str = "mutation { selfSignIn { id } }";
const SCAN: &str = r#"mutation { scanRegister2(memberNumber: "1001") { state period { id } } }"#;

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

fn kiosk() -> AuthInfo {
    AuthInfo::Session {
        id: "kiosk-1".to_string(),
        location: "loc-a".to_string(),
    }
}

fn tally() -> AuthInfo {
    AuthInfo::Member {
        person_id: "alice".to_string(),
        location_id: "loc-a".to_string(),
        member_location_ids: vec!["loc-a".to_string()],
        user_id: None,
        is_super: false,
        user_location_ids: vec![],
        grant_id: "grant-1".to_string(),
        scope: seslogin::oauth::DEFAULT_SCOPE.to_string(),
    }
}

/// Alice (1001) of Unit A, with 300 finished sign-ins there. Her newest is later than any
/// open period the tests seed, so a walk of her history would have to pass them all.
fn app() -> Arc<TestApp> {
    let app = fake_app();
    seed_location(&app, "loc-a", "Unit A");
    seed_location(&app, "loc-b", "Unit B");
    seed_person(&app, "alice", "loc-a", "Alice", "Anderson", "1001", None);
    for i in 0..300 {
        let mut past = open(&format!("past-{i}"), "alice", "loc-a", T0 + 10_000 + i);
        past.end_time = Some(past.start_time + 60);
        seed_period(&app, past);
    }
    Arc::new(app)
}

fn open(id: &str, person_id: &str, location_id: &str, start_time: u64) -> db::Period {
    db::Period {
        id: id.to_string(),
        person_id: Some(person_id.to_string()),
        guest_name: None,
        comment: None,
        location_id: location_id.to_string(),
        category_id: None,
        start_time,
        end_time: None,
        signed_in_session_id: None,
        signed_out_session_id: None,
        version: 1,
        nitc_event_id: None,
        nitc_participant_id: None,
        nitc_exported_version: None,
        deleted: None,
        created_at: Some(start_time),
        updated_at: Some(start_time),
    }
}

async fn run(app: &Arc<TestApp>, auth: AuthInfo, query: &str) -> serde_json::Value {
    let schema = graphql::build_schema(app.clone(), webauthn());
    let request = Request::new(query)
        .data(auth)
        .data(app.clone())
        .data(graphql::get_dataloader(app.clone()));
    let response = schema.execute(request).await;
    assert!(response.errors.is_empty(), "{:?}", response.errors);
    response.data.into_json().unwrap()
}

/// The period listings made since the last call.
fn lists(app: &TestApp) -> Vec<&'static str> {
    std::mem::take(&mut *app.db.period_lists.lock().unwrap())
}

async fn lookup(app: &TestApp) -> Option<String> {
    db::open_period_at(&app.db, "alice", "loc-a")
        .await
        .unwrap()
        .map(|p| p.id)
}

#[tokio::test]
async fn a_signed_in_member_is_found_without_reading_their_history() {
    let app = app();
    seed_period(&app, open("here", "alice", "loc-a", T0));

    let data = run(&app, kiosk(), SCAN).await;
    assert_eq!(data["scanRegister2"]["state"], "SIGN_OUT_PENDING");
    assert_eq!(data["scanRegister2"]["period"]["id"], "here");
    assert_eq!(lists(&app), ["location"]);

    let data = run(&app, tally(), STATUS).await;
    assert_eq!(data["selfSignInStatus"]["openPeriod"]["id"], "here");
    assert_eq!(lists(&app), ["location"]);

    let data = run(&app, tally(), SIGN_IN).await;
    assert_eq!(data["selfSignIn"]["id"], "here");
    assert_eq!(lists(&app), ["location"]);
}

#[tokio::test]
async fn a_signed_out_member_signs_in_without_reading_their_history() {
    for (auth, query) in [(kiosk(), SCAN), (tally(), SIGN_IN)] {
        let app = app();
        // Open at another unit only, so not signed in here.
        seed_period(&app, open("away", "alice", "loc-b", T0));
        run(&app, auth, query).await;
        assert_eq!(lists(&app), ["location"], "{query}");
        let new = lookup(&app).await.expect("signed in");
        assert_ne!(new, "away");
        assert_eq!(app.db.periods.lock().unwrap().len(), 302, "{query}");
    }
}

#[tokio::test]
async fn the_newest_open_period_here_wins() {
    let app = app();
    seed_period(&app, open("older", "alice", "loc-a", T0));
    seed_period(&app, open("newer", "alice", "loc-a", T0 + 10));
    // Newer still, but none of them is Alice signed in at this unit.
    seed_period(&app, open("away", "alice", "loc-b", T0 + 20));
    seed_period(&app, open("bob", "bob", "loc-a", T0 + 20));
    let mut deleted = open("deleted", "alice", "loc-a", T0 + 20);
    deleted.deleted = Some(T0 + 30);
    seed_period(&app, deleted);
    let mut guest = open("guest", "", "loc-a", T0 + 20);
    guest.person_id = None;
    guest.guest_name = Some("Alice Anderson".to_string());
    seed_period(&app, guest);

    assert_eq!(lookup(&app).await.as_deref(), Some("newer"));
}

/// Every position around the 100-row page boundary, with all the rows sharing one start
/// time so that only the id half of the cursor separates them.
#[tokio::test]
async fn a_match_on_a_later_page_is_found() {
    for (newer, calls) in [(99, 1), (100, 2), (101, 2), (250, 3)] {
        let app = app();
        // Ties list by id, descending, so "m" comes after every "z" and before every "a".
        for i in 0..newer {
            seed_period(&app, open(&format!("z{i:03}"), "bob", "loc-a", T0));
        }
        for i in 0..5 {
            seed_period(&app, open(&format!("a{i}"), "bob", "loc-a", T0));
        }
        seed_period(&app, open("m", "alice", "loc-a", T0));
        assert_eq!(lookup(&app).await.as_deref(), Some("m"), "{newer} newer");
        assert_eq!(lists(&app), vec!["location"; calls], "{newer} newer");
    }
}

#[tokio::test]
async fn the_lookup_ends_when_the_last_page_is_full() {
    let app = app();
    for i in 0..200 {
        seed_period(&app, open(&format!("z{i:03}"), "bob", "loc-a", T0));
    }
    assert_eq!(lookup(&app).await, None);
    assert_eq!(lists(&app), ["location"; 3]);
}

/// Reading a failure as "not signed in" would sign the member in twice.
#[tokio::test]
async fn a_failed_read_is_an_error() {
    let db = mockdb::Handler::new();
    assert!(db::open_period_at(&db, "alice", "loc-a").await.is_err());
}

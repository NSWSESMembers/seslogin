//! Which writes count as signing in or out for the metrics (`seslogin::metrics::events`),
//! run as real GraphQL documents by each kind of caller.

mod common;

use std::sync::Arc;

use async_graphql::Request;

use common::{FakeDb, fake_app, seed_category, seed_location, seed_person};
use seslogin::app::MyApp;
use seslogin::auth::AuthInfo;
use seslogin::clock::now_sec;
use seslogin::graphql;
use seslogin::metrics::events::{Attendance, Event, Kind, Method, capture};
use seslogin::{mockmail, mockqueue, mockrealtime};

type TestApp = MyApp<FakeDb, mockqueue::Handler, mockmail::Handler, mockrealtime::Handler>;

fn app() -> Arc<TestApp> {
    let app = fake_app();
    seed_location(&app, "loc-a", "Unit A");
    seed_person(&app, "alice", "loc-a", "Alice", "Anderson", "1001", None);
    seed_category(&app, "cat", "Training", true);
    Arc::new(app)
}

async fn run(app: &Arc<TestApp>, auth: AuthInfo, query: &str) -> (serde_json::Value, Vec<Event>) {
    let (response, events) = respond(app, auth, query).await;
    assert!(response.errors.is_empty(), "{:?}", response.errors);
    (response.data.into_json().unwrap(), events)
}

async fn respond(
    app: &Arc<TestApp>,
    auth: AuthInfo,
    query: &str,
) -> (async_graphql::Response, Vec<Event>) {
    let webauthn = webauthn_rs::prelude::WebauthnBuilder::new(
        "localhost",
        &url::Url::parse("http://localhost:5173").unwrap(),
    )
    .unwrap()
    .build()
    .unwrap();
    let schema = graphql::build_schema(app.clone(), Arc::new(webauthn));
    let request = Request::new(query)
        .data(auth)
        .data(app.clone())
        .data(graphql::get_dataloader(app.clone()));
    capture(schema.execute(request)).await
}

fn kiosk() -> AuthInfo {
    AuthInfo::Session {
        id: "kiosk-1".into(),
        location: "loc-a".into(),
    }
}

fn admin() -> AuthInfo {
    AuthInfo::User {
        id: "admin".into(),
        is_super: true,
        location_grants: vec![],
        location_read_only_grants: vec![],
        token_id: None,
        grant_id: None,
    }
}

fn member() -> AuthInfo {
    AuthInfo::Member {
        person_id: "alice".into(),
        location_id: "loc-a".into(),
        member_location_ids: vec!["loc-a".into()],
        user_id: None,
        is_super: false,
        user_location_ids: vec![],
        grant_id: "grant".into(),
        scope: seslogin::oauth::DEFAULT_SCOPE.into(),
    }
}

fn by(method: Method, person_id: Option<&str>) -> Attendance {
    Attendance {
        location_id: "loc-a".into(),
        method,
        kind: Kind::Member,
        person_id: person_id.map(str::to_string),
    }
}

const SCAN: &str = r#"mutation { scanRegister2(memberNumber: "1001") { state period { id } } }"#;

async fn sign_in(app: &Arc<TestApp>) -> String {
    let (data, _) = run(app, kiosk(), SCAN).await;
    data["scanRegister2"]["period"]["id"]
        .as_str()
        .unwrap()
        .to_string()
}

fn times(id: &str) -> String {
    let now = now_sec();
    format!(
        r#"id: "{id}", startTime: {}, endTime: {now}, categoryId: "cat""#,
        now - 3600
    )
}

#[tokio::test]
async fn a_kiosk_sign_in_and_out_each_count_once() {
    let app = app();
    let (data, events) = run(&app, kiosk(), SCAN).await;
    assert_eq!(events, [Event::SignIn(by(Method::Kiosk, Some("alice")))]);
    let id = data["scanRegister2"]["period"]["id"].as_str().unwrap();

    // Scanning again only asks for the details.
    assert_eq!(run(&app, kiosk(), SCAN).await.1, []);

    let sign_out = format!("mutation {{ scanSignOut({}) {{ id }} }}", times(id));
    let (_, events) = run(&app, kiosk(), &sign_out).await;
    assert_eq!(events, [Event::SignOut(by(Method::Kiosk, Some("alice")))]);
    // A kiosk that never heard back repeats itself.
    assert_eq!(run(&app, kiosk(), &sign_out).await.1, []);
}

#[tokio::test]
async fn a_guest_counts_without_being_named() {
    let app = app();
    let (data, events) = run(
        &app,
        kiosk(),
        r#"mutation { scanGuestSignIn(name: "Gwen Guest") { id } }"#,
    )
    .await;
    let guest = Attendance {
        kind: Kind::Guest,
        ..by(Method::Kiosk, None)
    };
    assert_eq!(events, [Event::SignIn(guest.clone())]);
    let id = data["scanGuestSignIn"]["id"].as_str().unwrap();
    let sign_out = format!(r#"mutation {{ scanGuestSignOut(id: "{id}") {{ id }} }}"#);
    let (_, events) = run(&app, kiosk(), &sign_out).await;
    assert_eq!(events, [Event::SignOut(guest)]);
}

#[tokio::test]
async fn tally_counts_a_sign_in_only_when_it_opens_one() {
    let app = app();
    let query = "mutation { selfSignIn { id version } }";
    let (data, events) = run(&app, member(), query).await;
    assert_eq!(events, [Event::SignIn(by(Method::Tally, Some("alice")))]);
    assert_eq!(run(&app, member(), query).await.1, []);

    let id = data["selfSignIn"]["id"].as_str().unwrap();
    let sign_out = format!(
        "mutation {{ selfSignOut({}, expectedVersion: 1) {{ id }} }}",
        times(id)
    );
    let (_, events) = run(&app, member(), &sign_out).await;
    assert_eq!(events, [Event::SignOut(by(Method::Tally, Some("alice")))]);
}

#[tokio::test]
async fn an_edit_counts_only_when_it_closes_an_open_sign_in() {
    let app = app();
    let edit = |id: &str| {
        format!(
            "mutation {{ updatePeriodTimeCategory({}) {{ id }} }}",
            times(id)
        )
    };
    // An admin closing it doesn't show the member using anything.
    let id = sign_in(&app).await;
    let (_, events) = run(&app, admin(), &edit(&id)).await;
    assert_eq!(events, [Event::SignOut(by(Method::Admin, None))]);
    assert_eq!(run(&app, admin(), &edit(&id)).await.1, []);

    let id = sign_in(&app).await;
    let link = AuthInfo::PeriodLink {
        period_id: id.clone(),
    };
    let (_, events) = run(&app, link, &edit(&id)).await;
    assert_eq!(
        events,
        [Event::SignOut(by(Method::EditLink, Some("alice")))]
    );
}

#[tokio::test]
async fn an_edit_that_fails_after_closing_it_still_counts_once() {
    let app = app();
    let edits: [fn(&str) -> String; 2] = [
        |times| format!("mutation {{ updatePeriodTimeCategory({times}) {{ id }} }}"),
        |times| {
            format!(
                r#"mutation {{ updatePeriod({times}, personId: "alice", locationId: "loc-a") {{ id }} }}"#
            )
        },
    ];
    for edit in edits {
        let id = sign_in(&app).await;
        // `FakeDb` can't update NITC events, so that step fails with the edit saved.
        app.db
            .periods
            .lock()
            .unwrap()
            .get_mut(&id)
            .unwrap()
            .nitc_event_id = Some("event".into());
        let query = edit(&times(&id));
        let (response, events) = respond(&app, admin(), &query).await;
        assert_eq!(response.errors.len(), 1);
        assert_eq!(events, [Event::SignOut(by(Method::Admin, None))]);
        // The admin tries again.
        assert_eq!(respond(&app, admin(), &query).await.1, []);
    }
}

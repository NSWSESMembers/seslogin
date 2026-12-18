//! No two users may share an email: email-code sign-in refuses an address more than one
//! user has, without being able to say so.

mod common;

use std::sync::Arc;

use async_graphql::{Request, Response};

use common::{FakeDb, fake_app, seed_super_user};
use seslogin::app::MyApp;
use seslogin::auth::AuthInfo;
use seslogin::db::UserStore;
use seslogin::graphql;
use seslogin::mockmail;
use seslogin::mockqueue;
use seslogin::mockrealtime;

type TestApp = MyApp<FakeDb, mockqueue::Handler, mockmail::Handler, mockrealtime::Handler>;

fn app() -> Arc<TestApp> {
    let app = fake_app();
    seed_super_user(&app, "caller", true);
    Arc::new(app)
}

async fn run(app: &Arc<TestApp>, query: String) -> Response {
    let webauthn = webauthn_rs::prelude::WebauthnBuilder::new(
        "localhost",
        &url::Url::parse("http://localhost:5173").unwrap(),
    )
    .unwrap()
    .build()
    .unwrap();
    let auth = AuthInfo::User {
        id: "caller".to_string(),
        is_super: true,
        location_grants: vec![],
        location_read_only_grants: vec![],
        token_id: None,
        grant_id: None,
    };
    graphql::build_schema(app.clone(), Arc::new(webauthn))
        .execute(Request::new(query).data(auth))
        .await
}

async fn create(app: &Arc<TestApp>, email: &str) -> Response {
    run(
        app,
        format!(
            r#"mutation {{ createUser(email: "{email}", isSuper: false, locationGrants: []) {{ id }} }}"#
        ),
    )
    .await
}

async fn update(app: &Arc<TestApp>, id: &str, email: &str, enabled: bool) -> Response {
    run(
        app,
        format!(
            r#"mutation {{ updateUser(id: "{id}", email: "{email}", isSuper: false, isDev: false,
                enabled: {enabled}, locationGrants: []) {{ id }} }}"#
        ),
    )
    .await
}

async fn insert(app: &Arc<TestApp>, email: &str) -> String {
    app.db
        .create_user(email, false, vec![], vec![])
        .await
        .unwrap()
        .id
}

fn assert_ok(response: &Response) {
    assert!(response.errors.is_empty(), "{:?}", response.errors);
}

fn assert_refused(response: &Response, message: &str) {
    assert_eq!(response.errors.len(), 1, "{:?}", response.errors);
    assert!(
        response.errors[0].message.contains(message),
        "{:?}",
        response.errors
    );
}

/// How many users there are besides the caller.
fn user_count(app: &Arc<TestApp>) -> usize {
    app.db.users.lock().unwrap().len() - 1
}

#[tokio::test]
async fn a_second_user_with_the_email_is_refused_whatever_its_case() {
    let app = app();
    assert_ok(&create(&app, "Sam@example.com").await);
    for email in ["Sam@example.com", "sam@EXAMPLE.com", " sam@example.com "] {
        assert_refused(&create(&app, email).await, "already exists");
    }
    assert_eq!(user_count(&app), 1);
}

#[tokio::test]
async fn a_disabled_user_still_holds_their_email() {
    let app = app();
    let id = insert(&app, "sam@example.com").await;
    assert_ok(&update(&app, &id, "sam@example.com", false).await);
    assert_refused(
        &create(&app, "sam@example.com").await,
        "already exists (disabled)",
    );
}

#[tokio::test]
async fn an_update_cannot_take_another_users_email() {
    let app = app();
    insert(&app, "sam@example.com").await;
    let other = insert(&app, "alex@example.com").await;
    assert_refused(
        &update(&app, &other, "SAM@example.com", true).await,
        "already exists",
    );
    assert_eq!(
        app.db.users.lock().unwrap()[&other].email,
        "alex@example.com"
    );
}

#[tokio::test]
async fn a_user_can_keep_or_recase_their_own_email() {
    let app = app();
    let id = insert(&app, "sam@example.com").await;
    assert_ok(&update(&app, &id, "sam@example.com", true).await);
    assert_ok(&update(&app, &id, "Sam@Example.com", true).await);
    assert_eq!(app.db.users.lock().unwrap()[&id].email, "Sam@Example.com");
}

/// Otherwise a duplicate that already exists could never be sorted out in the app.
#[tokio::test]
async fn users_already_sharing_an_email_can_still_be_edited_apart() {
    let app = app();
    insert(&app, "sam@example.com").await;
    let spare = insert(&app, "sam@example.com").await;
    assert_ok(&update(&app, &spare, "sam@example.com", false).await);
    assert_ok(&update(&app, &spare, "spare@example.com", false).await);
}

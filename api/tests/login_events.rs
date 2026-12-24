//! What each way of logging in counts as for the metrics (`seslogin::metrics::events`).
//! The sites themselves say much less about why a login failed.

mod common;

use std::sync::Arc;

use async_graphql::{Request, Variables};
use serde_json::json;
use sha2::{Digest, Sha256};

use common::passkey::SoftPasskey;
use common::{FakeDb, fake_app, seed_location, seed_person, seed_user};
use seslogin::app::MyApp;
use seslogin::clock::now_sec;
use seslogin::db::{self, PasskeyOwner};
use seslogin::metrics::events::{Event, LoginMethod, LoginResult, LoginSite, capture};
use seslogin::{graphql, mockmail, mockqueue, mockrealtime};

type App = MyApp<FakeDb, mockqueue::Handler, mockmail::Handler, mockrealtime::Handler>;

/// Both a user and a member, so able to log in everywhere.
const EMAIL: &str = "u1@example.com";

fn app() -> Arc<App> {
    let app = fake_app();
    seed_location(&app, "loc-a", "Unit A");
    seed_person(&app, "alice", "loc-a", "Alice", "Anderson", "1001", None);
    app.db
        .persons
        .lock()
        .unwrap()
        .get_mut("alice")
        .unwrap()
        .email = Some(EMAIL.into());
    seed_user(&app, "u1", true);
    Arc::new(app)
}

async fn run(
    app: &Arc<App>,
    query: &str,
    variables: serde_json::Value,
) -> (async_graphql::Response, Vec<Event>) {
    let webauthn = webauthn_rs::prelude::WebauthnBuilder::new(
        common::passkey::RP_ID,
        &url::Url::parse(common::passkey::ORIGIN).unwrap(),
    )
    .unwrap()
    .build()
    .unwrap();
    let schema = graphql::build_schema(app.clone(), Arc::new(webauthn));
    let request = Request::new(query)
        .variables(Variables::from_json(variables))
        .data(app.clone())
        .data(graphql::get_dataloader(app.clone()));
    capture(schema.execute(request)).await
}

fn tally_request() -> serde_json::Value {
    json!({
        "clientId": "tally", "redirectUri": "tally://oauth/callback", "state": "xyz",
        "codeChallenge": "a".repeat(43), "codeChallengeMethod": "S256",
    })
}

async fn enter_code(app: &Arc<App>, site: LoginSite, code: &str) -> Vec<Event> {
    let (query, variables) = match site {
        LoginSite::Admin => (
            "mutation($e: String!, $c: String!) { verifyAuthCode(email: $e, code: $c) }",
            json!({"e": EMAIL, "c": code}),
        ),
        LoginSite::Tally => (
            "mutation($e: String!, $c: String!, $r: TallyAuthorizationInput!) {
                completeTallySignIn(email: $e, code: $c, request: $r) }",
            json!({"e": EMAIL, "c": code, "r": tally_request()}),
        ),
        LoginSite::MemberSettings => (
            "mutation($e: String!, $c: String!) { signInToMemberSettings(email: $e, code: $c) }",
            json!({"e": EMAIL, "c": code}),
        ),
    };
    run(app, query, variables).await.1
}

fn seed_code(app: &App, attempts: u64, expires_at: u64) {
    app.db.login_codes.lock().unwrap().insert(
        EMAIL.into(),
        db::LoginCode {
            email: EMAIL.into(),
            code_hash: hex::encode(Sha256::digest(b"123456")),
            expires_at,
            attempts,
            last_sent_at: 0,
        },
    );
}

#[tokio::test]
async fn a_code_counts_as_what_happened_to_it() {
    for site in [
        LoginSite::Admin,
        LoginSite::Tally,
        LoginSite::MemberSettings,
    ] {
        let app = app();
        let expect = |result| {
            [Event::Login {
                site,
                method: LoginMethod::Code,
                result,
            }]
        };
        let later = now_sec() + 60;
        assert_eq!(
            enter_code(&app, site, "123456").await,
            expect(LoginResult::NoCode)
        );
        seed_code(&app, 0, 1);
        assert_eq!(
            enter_code(&app, site, "123456").await,
            expect(LoginResult::CodeExpired)
        );
        seed_code(&app, 5, later);
        assert_eq!(
            enter_code(&app, site, "123456").await,
            expect(LoginResult::TooManyAttempts)
        );
        seed_code(&app, 0, later);
        assert_eq!(
            enter_code(&app, site, "000000").await,
            expect(LoginResult::WrongCode)
        );
        assert_eq!(
            enter_code(&app, site, "123456").await,
            expect(LoginResult::Success)
        );
        // Nobody left with the email.
        seed_code(&app, 0, later);
        app.db.users.lock().unwrap().clear();
        app.db.persons.lock().unwrap().clear();
        assert_eq!(
            enter_code(&app, site, "123456").await,
            expect(LoginResult::NoAccount)
        );
    }
}

/// Log in with `passkey` from start to finish, as the page does.
async fn use_passkey(app: &Arc<App>, site: LoginSite, passkey: &SoftPasskey) -> Vec<Event> {
    let begin = "mutation { beginPasskeyLogin { challengeId optionsJson } }";
    let begun = run(app, begin, json!({})).await.0.data.into_json().unwrap();
    let challenge = &begun["beginPasskeyLogin"];
    let assertion = passkey.assert(challenge["optionsJson"].as_str().unwrap());
    let id = challenge["challengeId"].as_str().unwrap();
    let query = match site {
        LoginSite::Admin => {
            "mutation($i: String!, $c: String!) {
                finishPasskeyLogin(challengeId: $i, credentialJson: $c) }"
        }
        LoginSite::Tally => {
            "mutation($i: String!, $c: String!, $r: TallyAuthorizationInput!) {
                completeTallyPasskeySignIn(challengeId: $i, credentialJson: $c, request: $r) }"
        }
        LoginSite::MemberSettings => unreachable!("codes only"),
    };
    let mut variables = json!({"i": id, "c": assertion});
    if site == LoginSite::Tally {
        variables["r"] = tally_request();
    }
    run(app, query, variables).await.1
}

#[tokio::test]
async fn a_passkey_counts_as_what_happened_to_it() {
    for site in [LoginSite::Admin, LoginSite::Tally] {
        let app = app();
        let expect = |result| {
            [Event::Login {
                site,
                method: LoginMethod::Passkey,
                result,
            }]
        };
        let passkey = SoftPasskey::new("phone");
        assert_eq!(
            use_passkey(&app, site, &passkey).await,
            expect(LoginResult::PasskeyRefused)
        );
        app.db.webauthn_credentials.lock().unwrap().insert(
            passkey.id(),
            passkey.credential(PasskeyOwner::User("u1".into())),
        );
        assert_eq!(
            use_passkey(&app, site, &passkey).await,
            expect(LoginResult::Success)
        );
        app.db.users.lock().unwrap().get_mut("u1").unwrap().enabled = false;
        assert_eq!(
            use_passkey(&app, site, &passkey).await,
            expect(LoginResult::NoAccount)
        );
    }
}

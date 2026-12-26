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
use seslogin::tally_sign_in::PASSKEY_NOT_RECOGNISED;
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
        // Its code stays, so it goes on saying so.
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

/// The results of entering `code` `times` times at once.
async fn enter_code_together(
    app: &Arc<App>,
    site: LoginSite,
    code: &str,
    times: usize,
) -> Vec<LoginResult> {
    let entered = async_graphql::futures_util::future::join_all(
        (0..times).map(|_| enter_code(app, site, code)),
    )
    .await;
    entered
        .into_iter()
        .flatten()
        .map(|event| match event {
            Event::Login { result, .. } => result,
            other => panic!("unexpected {other:?}"),
        })
        .collect()
}

fn count(results: &[LoginResult], result: LoginResult) -> usize {
    results.iter().filter(|r| **r == result).count()
}

#[tokio::test]
async fn attempts_made_together_keep_to_the_limits() {
    for site in [
        LoginSite::Admin,
        LoginSite::Tally,
        LoginSite::MemberSettings,
    ] {
        let app = app();
        let later = now_sec() + 60;
        seed_code(&app, 0, later);
        let wrong = enter_code_together(&app, site, "000000", 40).await;
        assert_eq!(count(&wrong, LoginResult::WrongCode), 5, "{site:?}");
        assert_eq!(count(&wrong, LoginResult::TooManyAttempts), 35, "{site:?}");

        seed_code(&app, 0, later);
        let right = enter_code_together(&app, site, "123456", 5).await;
        assert_eq!(count(&right, LoginResult::Success), 1, "{site:?}");
        assert_eq!(count(&right, LoginResult::NoCode), 4, "{site:?}");
    }
}

/// Log in with `passkey` from start to finish, as the page does.
async fn use_passkey(app: &Arc<App>, site: LoginSite, passkey: &SoftPasskey) -> Vec<Event> {
    use_passkey_with_reads(app, site, passkey, None).await.1
}

/// The same, with the database failing after `reads` more passkey reads.
async fn use_passkey_with_reads(
    app: &Arc<App>,
    site: LoginSite,
    passkey: &SoftPasskey,
    reads: Option<usize>,
) -> (async_graphql::Response, Vec<Event>) {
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
    *app.db.passkey_reads_left.lock().unwrap() = reads;
    run(app, query, variables).await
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

#[tokio::test]
async fn a_database_failure_is_not_the_passkeys_fault() {
    for site in [LoginSite::Admin, LoginSite::Tally] {
        // Reading the challenge fails, then reading the passkey.
        for reads in [0, 1] {
            let app = app();
            let passkey = SoftPasskey::new("phone");
            app.db.webauthn_credentials.lock().unwrap().insert(
                passkey.id(),
                passkey.credential(PasskeyOwner::User("u1".into())),
            );
            let (response, events) =
                use_passkey_with_reads(&app, site, &passkey, Some(reads)).await;
            assert_eq!(
                events,
                [Event::Login {
                    site,
                    method: LoginMethod::Passkey,
                    result: LoginResult::Error,
                }],
                "{site:?} after {reads} reads"
            );
            // Not a refusal, so Tally's page doesn't say the passkey wasn't recognised.
            assert_eq!(response.errors.len(), 1);
            assert_ne!(response.errors[0].message, PASSKEY_NOT_RECOGNISED);
        }
    }
}

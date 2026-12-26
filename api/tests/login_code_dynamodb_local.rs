//! The email login code writes against a real DynamoDB: DynamoDB Local, never AWS.
//!
//! `FakeDb` applies the same rules, but can't check the condition expressions, what a
//! failed condition returns, or that DynamoDB applies writes sent together one at a time.
//! Opt-in, since CI has no DynamoDB Local:
//!
//! ```sh
//! make local-up local-tables
//! set -a && . ../local/local.env && set +a
//! cargo test --test login_code_dynamodb_local -- --ignored
//! ```
//!
//! Refuses to run unless `AWS_ENDPOINT_URL_DYNAMODB` is on localhost. Each run uses
//! fresh emails, and leaves behind one user with no access to any unit.

use std::sync::Arc;

use async_graphql::futures_util::future::join_all;
use async_graphql::{Request, Variables};
use serde_json::json;

use seslogin::db::{LoginCodeAttempt, LoginCodePut, LoginCodeStore as _, UserStore as _};
use seslogin::server_secret::ServerSecret;
use seslogin::{graphql, mockmail, mockqueue, mockrealtime};

async fn local_handler() -> seslogin::dynamodb::Handler {
    let endpoint = std::env::var("AWS_ENDPOINT_URL_DYNAMODB").unwrap_or_default();
    assert!(
        endpoint.starts_with("http://localhost:") || endpoint.starts_with("http://127.0.0.1:"),
        "AWS_ENDPOINT_URL_DYNAMODB must point at DynamoDB Local (source local/local.env), got {endpoint:?}"
    );
    seslogin::dynamodb::Handler::new("seslogin_local", false).await
}

fn fresh_email() -> String {
    format!("{}@seslogin.test", seslogin::nonce::generate_nonce(8)).to_lowercase()
}

#[tokio::test]
#[ignore = "needs DynamoDB Local; see the module docs"]
async fn attempts_made_together_keep_to_the_limit() {
    let h = local_handler().await;
    let email = fresh_email();
    let now = seslogin::clock::now_sec();
    // Nothing to try, and trying leaves nothing behind.
    for _ in 0..2 {
        assert_eq!(
            h.count_login_code_attempt(&email, now, 5).await.unwrap(),
            LoginCodeAttempt::NoCode
        );
    }
    assert_eq!(
        h.put_login_code(&email, "one", now + 600, now, 30)
            .await
            .unwrap(),
        LoginCodePut::Stored { replaced: None }
    );

    let attempts = join_all(
        (0..40).map(|_| async { h.count_login_code_attempt(&email, now, 5).await.unwrap() }),
    )
    .await;
    let mut counted: Vec<u64> = attempts
        .iter()
        .filter_map(|a| match a {
            LoginCodeAttempt::Counted(code) => Some(code.attempts),
            LoginCodeAttempt::TooManyAttempts => None,
            other => panic!("unexpected {other:?}"),
        })
        .collect();
    counted.sort();
    assert_eq!(counted, [1, 2, 3, 4, 5]);

    // The next code still has to wait, and starts the count again.
    let LoginCodePut::TooSoon(last) = h
        .put_login_code(&email, "two", now + 629, now + 29, 30)
        .await
        .unwrap()
    else {
        panic!("replaced too soon");
    };
    assert_eq!((last.code_hash.as_str(), last.last_sent_at), ("one", now));
    let LoginCodePut::Stored {
        replaced: Some(replaced),
    } = h
        .put_login_code(&email, "two", now + 630, now + 30, 30)
        .await
        .unwrap()
    else {
        panic!("not replaced");
    };
    assert_eq!(replaced.code_hash, "one");
    let LoginCodeAttempt::Counted(code) = h
        .count_login_code_attempt(&email, now + 629, 5)
        .await
        .unwrap()
    else {
        panic!("not counted");
    };
    assert_eq!((code.code_hash.as_str(), code.attempts), ("two", 1));
    assert!(matches!(
        h.count_login_code_attempt(&email, now + 630, 5)
            .await
            .unwrap(),
        LoginCodeAttempt::Expired(_)
    ));

    // Only the current code can be taken, and only once.
    assert!(!h.take_login_code(&email, "one").await.unwrap());
    let taken = join_all((0..5).map(|_| h.take_login_code(&email, "two"))).await;
    assert_eq!(
        taken.into_iter().filter(|t| *t.as_ref().unwrap()).count(),
        1
    );
}

/// The admin login from end to end. Tally's and the member settings page's are checked
/// against `FakeDb`, in `login_events.rs` and their own tests.
#[tokio::test]
#[ignore = "needs DynamoDB Local; see the module docs"]
async fn an_admin_code_is_sent_once_and_signs_in_once() {
    let h = local_handler().await;
    let email = fresh_email();
    h.create_user(&email, false, vec![], vec![]).await.unwrap();
    let app = Arc::new(seslogin::app::new(
        h,
        ServerSecret::new("test-secret"),
        0,
        mockqueue::Handler::new(),
        mockmail::Handler::new(),
        mockrealtime::Handler::new("test"),
    ));
    let webauthn = webauthn_rs::prelude::WebauthnBuilder::new(
        "localhost",
        &url::Url::parse("http://localhost:5173").unwrap(),
    )
    .unwrap()
    .build()
    .unwrap();
    let schema = graphql::build_schema(app.clone(), Arc::new(webauthn));
    let run = |query: &'static str, variables: serde_json::Value| {
        schema.execute(Request::new(query).variables(Variables::from_json(variables)))
    };

    // Turnstile is off in local/local.env.
    join_all((0..5).map(|_| {
        run(
            "mutation($e: String!) { requestAuthCode(email: $e, turnstileToken: \"\") }",
            json!({ "e": email }),
        )
    }))
    .await;
    let sent = app.mail.sent();
    assert_eq!(sent.len(), 1);
    let code: String = sent[0]
        .body
        .split("code is: ")
        .nth(1)
        .unwrap()
        .chars()
        .take(6)
        .collect();

    let responses = join_all((0..5).map(|_| {
        run(
            "mutation($e: String!, $c: String!) { verifyAuthCode(email: $e, code: $c) }",
            json!({ "e": email, "c": code }),
        )
    }))
    .await;
    let tokens = responses
        .into_iter()
        .filter(|r| r.data.clone().into_json().unwrap()["verifyAuthCode"].is_string())
        .count();
    assert_eq!(tokens, 1);
}

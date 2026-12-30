//! Reading rows by id against a real DynamoDB: DynamoDB Local, never AWS.
//!
//! DynamoDB refuses a whole batch read that has an empty id or the same id twice, which
//! `FakeDb` doesn't. Opt-in, since CI has no DynamoDB Local:
//!
//! ```sh
//! make local-up local-tables
//! set -a && . ../local/local.env && set +a
//! cargo test --test batch_get_dynamodb_local -- --ignored
//! ```
//!
//! Refuses to run unless `AWS_ENDPOINT_URL_DYNAMODB` is on localhost. Each run uses
//! fresh emails, and leaves behind two users with no access to any unit.

use seslogin::db::UserStore as _;

async fn local_handler() -> seslogin::dynamodb::Handler {
    let endpoint = std::env::var("AWS_ENDPOINT_URL_DYNAMODB").unwrap_or_default();
    assert!(
        endpoint.starts_with("http://localhost:") || endpoint.starts_with("http://127.0.0.1:"),
        "AWS_ENDPOINT_URL_DYNAMODB must point at DynamoDB Local (source local/local.env), got {endpoint:?}"
    );
    seslogin::dynamodb::Handler::new("seslogin_local", false).await
}

#[tokio::test]
#[ignore = "needs DynamoDB Local; see the module docs"]
async fn each_id_is_answered_in_its_place() {
    let h = local_handler().await;
    let mut made = vec![];
    for _ in 0..2 {
        let email = format!("{}@seslogin.test", seslogin::nonce::generate_nonce(8)).to_lowercase();
        made.push(h.create_user(&email, false, vec![], vec![]).await.unwrap());
    }
    let (a, b) = (&made[0], &made[1]);
    let (a_id, b_id) = (a.id.as_str(), b.id.as_str());

    let rows = h
        .get_users(&[b_id, "", a_id, b_id, "nobody", a_id])
        .await
        .unwrap();
    let ids: Vec<Option<&str>> = rows
        .iter()
        .map(|row| row.as_ref().map(|user| user.id.as_str()))
        .collect();
    assert_eq!(
        ids,
        [Some(b_id), None, Some(a_id), Some(b_id), None, Some(a_id)]
    );
    assert_eq!(rows[0], rows[3]);

    // With nothing left to ask for, DynamoDB isn't asked.
    assert_eq!(h.get_users(&["", ""]).await.unwrap(), [None, None]);
    assert!(h.get_users::<&str>(&[]).await.unwrap().is_empty());

    // More than one request holds, repeats included.
    let many: Vec<&str> = (0..250)
        .map(|n| if n % 2 == 0 { a_id } else { b_id })
        .collect();
    let rows = h.get_users(&many).await.unwrap();
    assert_eq!(rows.len(), 250);
    for (id, row) in many.iter().zip(&rows) {
        assert_eq!(row.as_ref().unwrap().id, *id);
    }
}

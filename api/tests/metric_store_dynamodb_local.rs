//! The metric table's writes against a real DynamoDB: DynamoDB Local, never AWS.
//!
//! `FakeDb` can't check the update expression, or that a repeated transaction adds
//! nothing. Opt-in, since CI has no DynamoDB Local:
//!
//! ```sh
//! make local-up local-tables
//! set -a && . ../local/local.env && set +a
//! cargo test --test metric_store_dynamodb_local -- --ignored
//! ```
//!
//! Refuses to run unless `AWS_ENDPOINT_URL_DYNAMODB` is on localhost. Each run uses
//! series of its own, which stay until their TTL.

use std::collections::BTreeMap;
use std::sync::Arc;

use seslogin::db::{MetricIncrement, MetricRow, MetricStore as _};

async fn local_handler() -> seslogin::dynamodb::Handler {
    let endpoint = std::env::var("AWS_ENDPOINT_URL_DYNAMODB").unwrap_or_default();
    assert!(
        endpoint.starts_with("http://localhost:") || endpoint.starts_with("http://127.0.0.1:"),
        "AWS_ENDPOINT_URL_DYNAMODB must point at DynamoDB Local (source local/local.env), got {endpoint:?}"
    );
    seslogin::dynamodb::Handler::new("seslogin_local", false).await
}

fn increment(run: &str, n: usize) -> MetricIncrement {
    MetricIncrement {
        metric: "test_metric".into(),
        labels: BTreeMap::from([("run".into(), run.into()), ("n".into(), n.to_string())]),
        values: BTreeMap::from([("total".into(), 1.0), ("le_0.5".into(), 0.25)]),
    }
}

async fn rows(h: &seslogin::dynamodb::Handler, run: &str) -> Vec<MetricRow> {
    h.read_metrics()
        .await
        .unwrap()
        .series
        .into_iter()
        .map(|row| row.unwrap())
        .filter(|row| row.labels.get("run").is_some_and(|r| r == run))
        .collect()
}

#[tokio::test]
#[ignore = "needs DynamoDB Local"]
async fn a_batch_adds_once_and_batches_add_up() {
    let h = local_handler().await;
    let run = nanoid::nanoid!(12);
    let now = seslogin::clock::now_sec();
    // More than one transaction holds.
    let batch = Vec::from_iter((0..150).map(|n| increment(&run, n)));

    h.add_metrics(&format!("{run}-a"), &batch, now)
        .await
        .unwrap();
    h.add_metrics(&format!("{run}-a"), &batch, now)
        .await
        .unwrap();
    let first = rows(&h, &run).await;
    assert_eq!(first.len(), 150);
    assert!(first.iter().all(|row| row.values["total"] == 1.0
        && row.values["le_0.5"] == 0.25
        && row.last_event_at == now));

    h.add_metrics(&format!("{run}-b"), &batch[..1], now + 5)
        .await
        .unwrap();
    let second = rows(&h, &run).await;
    let added = second.iter().find(|row| row.labels["n"] == "0").unwrap();
    assert_eq!(added.values["total"], 2.0);
    assert_eq!(added.values["le_0.5"], 0.5);
    assert_eq!(added.last_event_at, now + 5);
}

/// Several log groups' batches reach the same series at once.
#[tokio::test]
#[ignore = "needs DynamoDB Local"]
async fn concurrent_batches_all_count() {
    let h = Arc::new(local_handler().await);
    let run = nanoid::nanoid!(12);
    let now = seslogin::clock::now_sec();
    let mut adds = tokio::task::JoinSet::new();
    for i in 0..10 {
        let (h, run) = (h.clone(), run.clone());
        adds.spawn(async move {
            h.add_metrics(&format!("{run}-{i}"), &[increment(&run, 0)], now)
                .await
        });
    }
    for result in adds.join_all().await {
        result.unwrap();
    }
    assert_eq!(rows(&h, &run).await[0].values["total"], 10.0);
}

#[tokio::test]
#[ignore = "needs DynamoDB Local"]
async fn a_members_activity_only_moves_forward() {
    let h = local_handler().await;
    let id = nanoid::nanoid!(12);
    // A time no other run uses, so the row can be found.
    let at = seslogin::clock::now_sec() + 1_000_000 + rand::random_range(0..1_000_000_u64);
    for t in [at - 7, at, at - 3] {
        h.record_member_activity(&id, t).await.unwrap();
    }
    let active = h.read_metrics().await.unwrap().members_last_active;
    assert!(active.contains(&at));
    assert!(!active.contains(&(at - 7)) && !active.contains(&(at - 3)));
}

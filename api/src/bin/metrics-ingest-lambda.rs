//! `seslogin-metrics-ingest`: counts the API's log lines into the stored metrics. See
//! [`seslogin::metrics::ingest`].

use lambda_runtime::{Error as LambdaError, LambdaEvent, run, service_fn, tracing};
use serde_json::{Value, json};
use seslogin::cloudwatch_logs::LogsEvent;
use seslogin::{dynamodb, metrics::ingest};

#[tokio::main]
async fn main() -> Result<(), LambdaError> {
    tracing::init_default_subscriber();
    let prefix = std::env::var("DB_PREFIX").expect("DB_PREFIX must be set");
    let db = dynamodb::Handler::new(&prefix, false).await;
    let db = &db;
    run(service_fn(
        move |event: LambdaEvent<LogsEvent>| async move {
            let counted = ingest::ingest(db, &event.payload)
                .await
                .inspect_err(|e| tracing::error!("Failed to count log lines: {e:#}"))?;
            Ok::<Value, LambdaError>(json!({ "counted": counted }))
        },
    ))
    .await
}

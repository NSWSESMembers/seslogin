//! `seslogin-honeycomb`: sends the API Lambdas' request events to Honeycomb. See
//! [`seslogin::honeycomb`].

use lambda_runtime::{Error as LambdaError, LambdaEvent, run, service_fn, tracing};
use serde_json::{Value, json};
use seslogin::cloudwatch_logs::LogsEvent;
use seslogin::honeycomb::Client;

#[tokio::main]
async fn main() -> Result<(), LambdaError> {
    tracing::init_default_subscriber();
    let client = Client::from_env()?;
    let client = &client;
    run(service_fn(
        move |event: LambdaEvent<LogsEvent>| async move {
            let accepted = client
                .forward(event.payload)
                .await
                .inspect_err(|e| tracing::error!("Failed to send events to Honeycomb: {e:#}"))?;
            Ok::<Value, LambdaError>(json!({ "accepted": accepted }))
        },
    ))
    .await
}

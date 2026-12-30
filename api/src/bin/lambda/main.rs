mod errors;
mod handler;

use lambda_http::{Error, run, service_fn, tracing};
use seslogin::ably;
use seslogin::app;
use seslogin::audit::AuditingHandler;
use seslogin::auth;
use seslogin::db::{self, LocationStore};
use seslogin::dynamodb;
use seslogin::graphql;
use seslogin::mail;
use seslogin::queue;
use seslogin::realtime;
use seslogin::server_secret::ServerSecret;
use seslogin::sesmail;
use seslogin::sqs;
use std::env;
use std::sync::Arc;
use std::time::Duration;

/// The most a new instance waits for [`connect_to_database`]. Lambda allows 10 seconds for
/// everything before `run`.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

/// Make one small DynamoDB read, so the connection is open before the first request.
/// Setting it up is mostly CPU work, and Lambda gives an instance more CPU while it starts
/// than while it handles a request. The row doesn't exist; asking is enough.
///
/// A failure is only logged: the first request then connects for itself, as it would have.
async fn connect_to_database(db: &impl LocationStore) {
    match tokio::time::timeout(CONNECT_TIMEOUT, db.get_locations(&["warm-up"])).await {
        Ok(Ok(_)) => {}
        Ok(Err(e)) => tracing::warn!("couldn't connect to DynamoDB at start-up: {e}"),
        Err(_) => tracing::warn!("connecting to DynamoDB at start-up timed out"),
    }
}

#[tokio::main]
async fn main() -> Result<(), Error> {
    tracing::init_default_subscriber();

    // load JWT secret from env
    let secret = env::var("JWT_SECRET").expect("JWT_SECRET must be set");

    let key = ServerSecret::new(&secret);

    let queues = sqs::Queues::from_env().await?;
    let mailer = sesmail::Mailer::new().await;

    let read_only = env::var("READ_ONLY")
        .map(|v| v == "true" || v == "1")
        .unwrap_or(false);

    let db_prefix = env::var("DB_PREFIX").expect("DB_PREFIX must be set for dynamodb backend");
    let db = AuditingHandler::new(dynamodb::Handler::new(&db_prefix, read_only).await);
    connect_to_database(&db).await;
    let realtime = ably::Publisher::from_env(db_prefix);
    let app = Arc::new(app::new(db, key, 0, queues, mailer, realtime));
    let webauthn = Arc::new(app::build_webauthn().expect("WebAuthn build failed"));
    let schema = graphql::build_schema(app.clone(), webauthn);
    let handler = handler::Handler::new(app, schema);
    run(service_fn(|req| handler.handle_request(req))).await
}

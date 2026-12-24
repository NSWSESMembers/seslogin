//! `seslogin-metrics`: serves `/metrics` to Prometheus over a Function URL. See
//! [`seslogin::metrics`].

use lambda_http::http::{StatusCode, header};
use lambda_http::{Body, Error, Request, Response, run, service_fn, tracing};
use seslogin::dynamodb;
use seslogin::metrics::{self, exposition, http};

#[tokio::main]
async fn main() -> Result<(), Error> {
    tracing::init_default_subscriber();
    let prefix = std::env::var("DB_PREFIX").expect("DB_PREFIX must be set");
    let token_sha256 = std::env::var(http::TOKEN_HASH_VAR).unwrap_or_default();
    // Read-only, as its IAM role is.
    let db = dynamodb::Handler::new(&prefix, true).await;
    let (db, token_sha256) = (&db, token_sha256.as_str());
    run(service_fn(move |request: Request| async move {
        respond(db, token_sha256, &request).await
    }))
    .await
}

async fn respond(
    db: &dynamodb::Handler,
    token_sha256: &str,
    request: &Request,
) -> Result<Response<Body>, Error> {
    let header = |name| request.headers().get(name).and_then(|v| v.to_str().ok());
    // The URL is public: nothing is read before the token is checked.
    if !http::authorized(header(header::AUTHORIZATION), token_sha256) {
        return Ok(Response::builder()
            .status(StatusCode::UNAUTHORIZED)
            .header(header::WWW_AUTHENTICATE, "Bearer")
            .body(Body::Empty)?);
    }
    if request.uri().path() != "/metrics" {
        return Ok(Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(Body::Empty)?);
    }
    let text = metrics::scrape(db).await;
    let response = Response::builder().header(header::CONTENT_TYPE, exposition::CONTENT_TYPE);
    if http::accepts_gzip(header(header::ACCEPT_ENCODING)) {
        return Ok(response
            .header(header::CONTENT_ENCODING, "gzip")
            .body(Body::Binary(http::gzip(&text)?))?);
    }
    Ok(response.body(Body::Text(text))?)
}

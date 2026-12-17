//! Forwards the API Lambdas' `api_request` log lines ([`crate::telemetry::RequestEvent`]) to
//! Honeycomb. Runs in `seslogin-honeycomb`, which CloudWatch Logs invokes with a batch of
//! matching lines (`infra/honeycomb.tf`), so no API request ever waits on Honeycomb.
//!
//! Uses Honeycomb's batch API rather than its Firehose endpoint: that one keeps each log line
//! as a single string, and reads only the first event of a record holding several.

use std::io::Read as _;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use base64::Engine as _;
use chrono::{DateTime, SecondsFormat};
use flate2::read::GzDecoder;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

const API_KEY_VAR: &str = "HONEYCOMB_API_KEY";

/// US region. The dataset is created by its first event.
const BATCH_URL: &str = "https://api.honeycomb.io/1/batch/seslogin-api";

/// Inside the Lambda's 30s timeout, so a hung Honeycomb fails the invocation with an error.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

/// What CloudWatch Logs invokes a subscribed Lambda with.
#[derive(Deserialize)]
pub struct LogsEvent {
    awslogs: AwsLogs,
}

#[derive(Deserialize)]
struct AwsLogs {
    /// Base64 of gzipped JSON: a [`LogBatch`].
    data: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LogBatch {
    /// `CONTROL_MESSAGE` for CloudWatch's own reachability checks, which hold no log lines.
    message_type: String,
    log_events: Vec<LogLine>,
}

#[derive(Deserialize)]
struct LogLine {
    id: String,
    /// Milliseconds since the Unix epoch.
    timestamp: i64,
    message: String,
}

/// One event, as the batch API takes it.
#[derive(Debug, PartialEq, Serialize)]
struct BatchEvent {
    time: String,
    samplerate: u64,
    data: Map<String, Value>,
}

/// The batch API's answer for each event, in order.
#[derive(Deserialize)]
struct EventResult {
    status: u16,
    #[serde(default)]
    error: Option<String>,
}

pub struct Client {
    http: reqwest::Client,
    url: String,
    api_key: String,
}

impl Client {
    pub fn from_env() -> Result<Self> {
        let api_key = std::env::var(API_KEY_VAR).unwrap_or_default();
        if api_key.trim().is_empty() {
            bail!("{API_KEY_VAR} must be set");
        }
        Self::new(BATCH_URL, api_key.trim())
    }

    fn new(url: &str, api_key: &str) -> Result<Self> {
        Ok(Self {
            http: reqwest::Client::builder()
                .timeout(REQUEST_TIMEOUT)
                .build()
                .context("Failed to build Honeycomb HTTP client")?,
            url: url.to_owned(),
            api_key: api_key.to_owned(),
        })
    }

    /// Send a batch of log lines on, returning how many Honeycomb accepted.
    ///
    /// Fails, so that Lambda tries again, only when Honeycomb took none of them. An event it
    /// refuses by itself is logged and dropped: retrying would send the others twice.
    pub async fn forward(&self, event: LogsEvent) -> Result<usize> {
        let events = batch_events(decode(&event)?);
        if events.is_empty() {
            return Ok(0);
        }
        let response = self
            .http
            .post(&self.url)
            .header("X-Honeycomb-Team", &self.api_key)
            .json(&events)
            .send()
            .await
            .context("Honeycomb request failed")?;
        let status = response.status();
        let body = response
            .text()
            .await
            .context("Failed to read Honeycomb's response")?;
        if !status.is_success() {
            bail!("Honeycomb returned {status}: {body}");
        }
        let results: Vec<EventResult> =
            serde_json::from_str(&body).context("Unexpected response from Honeycomb")?;
        let refused = Vec::from_iter(results.iter().filter(|r| r.status >= 300));
        if let Some(first) = refused.first() {
            tracing::error!(
                refused = refused.len(),
                sent = events.len(),
                status = first.status,
                error = first.error.as_deref().unwrap_or_default(),
                "Honeycomb refused some events; showing the first",
            );
        }
        Ok(results.len() - refused.len())
    }
}

fn decode(event: &LogsEvent) -> Result<LogBatch> {
    let gzipped = base64::engine::general_purpose::STANDARD
        .decode(&event.awslogs.data)
        .context("Log batch is not base64")?;
    let mut json = String::new();
    GzDecoder::new(gzipped.as_slice())
        .read_to_string(&mut json)
        .context("Log batch is not gzipped text")?;
    serde_json::from_str(&json).context("Log batch is not the expected JSON")
}

fn batch_events(batch: LogBatch) -> Vec<BatchEvent> {
    if batch.message_type != "DATA_MESSAGE" {
        return Vec::new();
    }
    let mut events = Vec::with_capacity(batch.log_events.len());
    for line in &batch.log_events {
        match batch_event(line) {
            Ok(event) => events.push(event),
            // The ID finds the line in CloudWatch; its text isn't repeated here.
            Err(e) => tracing::error!(log_event_id = line.id, "Skipping a log line: {e:#}"),
        }
    }
    events
}

/// Move the fields Honeycomb takes beside the event's data out of it, and drop `sampled`, which
/// is true of every event sent.
fn batch_event(line: &LogLine) -> Result<BatchEvent> {
    let mut data: Map<String, Value> =
        serde_json::from_str(&line.message).context("not a JSON object")?;
    data.remove("sampled");
    let time = match data.remove("timestamp") {
        Some(Value::String(time)) => time,
        _ => DateTime::from_timestamp_millis(line.timestamp)
            .ok_or_else(|| anyhow!("timestamp out of range"))?
            .to_rfc3339_opts(SecondsFormat::Millis, true),
    };
    let samplerate = data
        .remove("SampleRate")
        .and_then(|rate| rate.as_u64())
        .unwrap_or(1);
    Ok(BatchEvent {
        time,
        samplerate,
        data,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;
    use std::sync::{Arc, Mutex};

    use flate2::{Compression, write::GzEncoder};
    use poem::{
        EndpointExt, Request, Route, Server, handler, listener::TcpAcceptor, post, web::Data,
    };
    use serde_json::json;

    fn logs_event(message_type: &str, messages: &[&str]) -> LogsEvent {
        let lines = Vec::from_iter(messages.iter().enumerate().map(|(i, message)| {
            json!({ "id": i.to_string(), "timestamp": 1_700_000_000_123_i64, "message": message })
        }));
        let batch = json!({
            "messageType": message_type,
            "owner": "123456789012",
            "logGroup": "/aws/lambda/seslogin-test-api",
            "logStream": "stream",
            "subscriptionFilters": ["honeycomb-api-requests"],
            "logEvents": lines,
        });
        let mut gzip = GzEncoder::new(Vec::new(), Compression::default());
        gzip.write_all(batch.to_string().as_bytes()).unwrap();
        let data = base64::engine::general_purpose::STANDARD.encode(gzip.finish().unwrap());
        serde_json::from_value(json!({ "awslogs": { "data": data } })).unwrap()
    }

    fn events_from(message_type: &str, messages: &[&str]) -> Value {
        let batch = decode(&logs_event(message_type, messages)).unwrap();
        serde_json::to_value(batch_events(batch)).unwrap()
    }

    #[test]
    fn every_line_becomes_an_event_with_its_own_time_and_rate() {
        let events = events_from(
            "DATA_MESSAGE",
            &[
                r#"{"timestamp":"2026-12-17T20:27:58.493Z","latency_ms":1.5,"sampled":true,"SampleRate":4}"#,
                r#"{"status":500,"sampled":true,"SampleRate":1}"#,
            ],
        );
        assert_eq!(
            events,
            json!([
                { "time": "2026-12-17T20:27:58.493Z", "samplerate": 4, "data": { "latency_ms": 1.5 } },
                { "time": "2023-11-14T22:13:20.123Z", "samplerate": 1, "data": { "status": 500 } },
            ])
        );
    }

    /// The event the API really logs, not a copy of it: renaming one of these fields there
    /// would otherwise go unnoticed.
    #[test]
    fn the_apis_own_event_is_understood() {
        let line = crate::telemetry::example_event_json();
        let events = events_from("DATA_MESSAGE", &[&line]);
        let logged: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(events[0]["time"], logged["timestamp"]);
        assert_eq!(events[0]["samplerate"], logged["SampleRate"]);
        assert_eq!(events[0]["data"]["log_type"], "api_request");
        for moved in ["timestamp", "SampleRate", "sampled"] {
            assert!(logged.get(moved).is_some(), "{moved} is logged");
            assert!(events[0]["data"].get(moved).is_none(), "{moved} is moved");
        }
    }

    #[test]
    fn a_bad_line_does_not_lose_the_others() {
        let events = events_from("DATA_MESSAGE", &["not json", "42", r#"{"status":200}"#]);
        assert_eq!(events.as_array().unwrap().len(), 1);
    }

    #[test]
    fn control_messages_hold_no_events() {
        let events = events_from("CONTROL_MESSAGE", &["CWL CONTROL MESSAGE: checking health"]);
        assert_eq!(events, json!([]));
    }

    #[derive(Default)]
    struct Captured {
        team: Option<String>,
        body: Value,
    }

    /// A fake Honeycomb that records the request and answers with `response`.
    async fn fake_honeycomb(status: u16, response: &'static str) -> (Client, Arc<Mutex<Captured>>) {
        #[handler]
        async fn batch(
            req: &Request,
            body: String,
            Data(state): Data<&(Arc<Mutex<Captured>>, u16, &'static str)>,
        ) -> poem::Response {
            let (captured, status, response) = state;
            let mut c = captured.lock().unwrap();
            c.team = req.header("x-honeycomb-team").map(str::to_string);
            c.body = serde_json::from_str(&body).unwrap();
            poem::Response::builder()
                .status(poem::http::StatusCode::from_u16(*status).unwrap())
                .body(*response)
        }

        let captured = Arc::new(Mutex::new(Captured::default()));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = Route::new().at("/1/batch/test", post(batch)).data((
            captured.clone(),
            status,
            response,
        ));
        let acceptor = TcpAcceptor::from_tokio(listener).unwrap();
        tokio::spawn(Server::new_with_acceptor(acceptor).run(app));
        let client = Client::new(&format!("http://{addr}/1/batch/test"), "key").unwrap();
        (client, captured)
    }

    #[tokio::test]
    async fn sends_the_batch_and_counts_what_was_accepted() {
        let (client, captured) =
            fake_honeycomb(200, r#"[{"status":202},{"status":400,"error":"too big"}]"#).await;
        let event = logs_event("DATA_MESSAGE", &[r#"{"n":1}"#, r#"{"n":2}"#]);
        assert_eq!(client.forward(event).await.unwrap(), 1);
        let captured = captured.lock().unwrap();
        assert_eq!(captured.team.as_deref(), Some("key"));
        assert_eq!(captured.body[1]["data"]["n"], 2);
    }

    #[tokio::test]
    async fn fails_when_honeycomb_takes_nothing_so_lambda_retries() {
        let (client, _) = fake_honeycomb(401, r#"{"error":"unknown API key"}"#).await;
        let event = logs_event("DATA_MESSAGE", &[r#"{"n":1}"#]);
        let error = client.forward(event).await.unwrap_err().to_string();
        assert!(error.contains("401"), "{error}");
        assert!(error.contains("unknown API key"), "{error}");
    }
}

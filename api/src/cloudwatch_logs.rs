//! What CloudWatch Logs invokes a subscribed Lambda with: a batch of matching log lines.
//! Read by [`crate::honeycomb`] and [`crate::metrics::ingest`].

use std::io::Read as _;

use anyhow::{Context, Result};
use base64::Engine as _;
use flate2::read::GzDecoder;
use serde::Deserialize;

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
pub(crate) struct LogBatch {
    /// `CONTROL_MESSAGE` for CloudWatch's own reachability checks, which hold no log lines.
    message_type: String,
    /// A Lambda's is `/aws/lambda/<function name>`.
    pub(crate) log_group: String,
    pub(crate) log_stream: String,
    log_events: Vec<LogLine>,
}

#[derive(Deserialize)]
pub(crate) struct LogLine {
    pub(crate) id: String,
    /// Milliseconds since the Unix epoch.
    pub(crate) timestamp: i64,
    pub(crate) message: String,
}

impl LogBatch {
    /// The batch's log lines: none for a control message.
    pub(crate) fn lines(&self) -> &[LogLine] {
        if self.message_type == "DATA_MESSAGE" {
            &self.log_events
        } else {
            &[]
        }
    }
}

pub(crate) fn decode(event: &LogsEvent) -> Result<LogBatch> {
    let gzipped = base64::engine::general_purpose::STANDARD
        .decode(&event.awslogs.data)
        .context("Log batch is not base64")?;
    let mut json = String::new();
    GzDecoder::new(gzipped.as_slice())
        .read_to_string(&mut json)
        .context("Log batch is not gzipped text")?;
    serde_json::from_str(&json).context("Log batch is not the expected JSON")
}

/// The event CloudWatch Logs would send for `messages` logged to `log_group`.
#[cfg(test)]
pub(crate) fn example_event(message_type: &str, log_group: &str, messages: &[&str]) -> LogsEvent {
    use flate2::{Compression, write::GzEncoder};
    use serde_json::json;
    use std::io::Write as _;

    let lines = Vec::from_iter(messages.iter().enumerate().map(|(i, message)| {
        json!({ "id": i.to_string(), "timestamp": 1_700_000_000_123_i64, "message": message })
    }));
    let batch = json!({
        "messageType": message_type,
        "owner": "123456789012",
        "logGroup": log_group,
        "logStream": "stream",
        "subscriptionFilters": ["filter"],
        "logEvents": lines,
    });
    let mut gzip = GzEncoder::new(Vec::new(), Compression::default());
    gzip.write_all(batch.to_string().as_bytes()).unwrap();
    let data = base64::engine::general_purpose::STANDARD.encode(gzip.finish().unwrap());
    serde_json::from_value(json!({ "awslogs": { "data": data } })).unwrap()
}

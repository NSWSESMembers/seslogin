//! Counting log lines into the stored metrics. Runs in `seslogin-metrics-ingest`, which
//! CloudWatch Logs invokes with each batch of lines matching `infra/metrics.tf`'s filters.
//!
//! A batch is added once however often it is delivered (see
//! [`db::MetricStore::add_metrics`]), so a failed run can simply be retried: Lambda does,
//! twice, within a few minutes. After that the batch is lost, and the counters are short
//! by what was in it.

use std::collections::BTreeMap;

use anyhow::{Context as _, Result};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::events::Event;
use super::exposition::labels;
use super::ses_events::{self, SesEvent};
use super::stored::{
    API_COLD_STARTS, API_DYNAMODB_UNITS, API_REQUEST_DURATION, API_REQUESTS, EMAIL_EVENTS, EMAILS,
    INGESTED, Increments, JOB_RUNS, JOB_SECONDS, LOGINS_TOTAL, NITC_EXPORTS, SIGN_INS, SIGN_OUTS,
    attendance_labels, email_event_labels, email_labels, job_labels, login_labels, nitc_labels,
};
use crate::cloudwatch_logs::{LogBatch, LogLine, LogsEvent, decode};
use crate::db;

/// The operations SESLogin's own pages send before anyone is signed in. An operation's
/// name is whatever the client says it is, so without a sign-in only these are believed:
/// anyone could otherwise create series without end.
const PUBLIC_OPERATIONS: &[&str] = &[
    "BeginPasskeyLogin",
    "BeginTallyPasskeyRegistration",
    "CompleteTallyPasskeySignIn",
    "ContinueTallySignIn",
    "FinishPasskeyLogin",
    "FinishTallyPasskeyRegistration",
    "HomeEnvironmentProbeQuery",
    "KioskEnrollmentRealtimeToken",
    "KioskSubmitEnrollmentKey",
    "MemberSettings",
    "RedeemTallySignInCode",
    "RequestAuthCode",
    "RequestMemberSettingsCode",
    "RequestTallySignInCode",
    "SignInToMemberSettings",
    "SignOutOfMemberSettings",
    "TallySignInRequest",
    "UpdateMemberSettings",
    "VerifyAuthCode",
];

/// Longer than any operation of ours.
const MAX_OPERATION_CHARS: usize = 80;

/// The parts of [`crate::telemetry::RequestEvent`] that are counted.
#[derive(Deserialize)]
struct ApiRequest {
    status: u16,
    cold_start: bool,
    operation_type: String,
    operation_name: String,
    auth_outcome: String,
    latency_ms: f64,
    graphql_error_count: usize,
    #[serde(default)]
    graphql_error_codes: String,
    rru: f64,
    wru: f64,
}

impl ApiRequest {
    fn has_error_code(&self, code: &str) -> bool {
        self.graphql_error_codes.split(',').any(|c| c == code)
    }

    fn result(&self) -> &'static str {
        match self.auth_outcome.as_str() {
            "rejected" => return "auth_rejected",
            "clock_skew" => return "clock_skew",
            _ => {}
        }
        if self.status >= 500 || self.has_error_code("INTERNAL") {
            "server_error"
        } else if self.status >= 400 {
            "client_error"
        } else if self.graphql_error_count > 0 {
            "graphql_error"
        } else {
            "ok"
        }
    }

    /// The operation's name, or `other` for one that could be anything at all.
    fn operation(&self) -> &str {
        let name = self.operation_name.as_str();
        // Names the server gave: the OAuth and MCP routes, and `unknown`.
        let ours = name == "unknown" || name.starts_with("oauth:") || name.starts_with("mcp:");
        let believed = ours || self.auth_outcome == "ok" || PUBLIC_OPERATIONS.contains(&name);
        let well_formed = name.len() <= MAX_OPERATION_CHARS
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_:/-".contains(&b));
        if believed && well_formed && !self.has_error_code("INVALID_DOCUMENT") {
            name
        } else {
            "other"
        }
    }

    fn count(&self, service: &str, increments: &mut Increments) {
        let operation = self.operation();
        increments.count(
            &API_REQUESTS,
            labels(&[
                ("service", service),
                ("operation_type", &self.operation_type),
                ("operation", operation),
                ("status", &self.status.to_string()),
                ("result", self.result()),
            ]),
            1.0,
        );
        increments.observe(
            &API_REQUEST_DURATION,
            labels(&[
                ("service", service),
                ("operation_type", &self.operation_type),
                ("operation", operation),
            ]),
            self.latency_ms / 1000.0,
        );
        if self.cold_start {
            increments.count(&API_COLD_STARTS, labels(&[("service", service)]), 1.0);
        }
        for (kind, units) in [("read", self.rru), ("write", self.wru)] {
            if units > 0.0 {
                increments.count(
                    &API_DYNAMODB_UNITS,
                    labels(&[("service", service), ("kind", kind)]),
                    units,
                );
            }
        }
    }
}

/// A log line we count, by its `log_type`.
#[derive(Deserialize)]
#[serde(tag = "log_type", rename_all = "snake_case")]
enum Counted {
    ApiRequest(ApiRequest),
    Metric(Event),
}

fn count_event(event: &Event, increments: &mut Increments) {
    match event {
        Event::SignIn(a) => {
            let labels = attendance_labels(&a.location_id, a.method, a.kind);
            increments.count(&SIGN_INS, labels, 1.0);
        }
        Event::SignOut(a) => {
            let labels = attendance_labels(&a.location_id, a.method, a.kind);
            increments.count(&SIGN_OUTS, labels, 1.0);
        }
        Event::Login {
            site,
            method,
            result,
        } => increments.count(&LOGINS_TOTAL, login_labels(*site, *method, *result), 1.0),
        Event::Email { kind, result } => {
            increments.count(&EMAILS, email_labels(*kind, *result), 1.0);
        }
        Event::JobRun {
            job,
            result,
            seconds,
        } => {
            increments.count(&JOB_RUNS, job_labels(job, *result), 1.0);
            increments.count(&JOB_SECONDS, labels(&[("worker", job)]), *seconds);
        }
        Event::NitcExport { stage, outcome } => {
            increments.count(&NITC_EXPORTS, nitc_labels(*stage, *outcome), 1.0);
        }
    }
}

/// The member an event shows using the system, if any.
fn active_member(event: &Event) -> Option<&str> {
    match event {
        Event::SignIn(a) | Event::SignOut(a) => a.person_id.as_deref(),
        Event::Login { .. }
        | Event::Email { .. }
        | Event::JobRun { .. }
        | Event::NitcExport { .. } => None,
    }
}

/// The Lambda a log group belongs to, or the log group's own name.
fn source(log_group: &str) -> &str {
    log_group.strip_prefix("/aws/lambda/").unwrap_or(log_group)
}

/// Names a batch by the lines in it, so a repeated delivery has the same token.
fn batch_token(batch: &LogBatch) -> String {
    let mut hasher = Sha256::new();
    hasher.update(&batch.log_group);
    hasher.update([0]);
    hasher.update(&batch.log_stream);
    for line in batch.lines() {
        hasher.update([0]);
        hasher.update(&line.id);
    }
    hex::encode(&hasher.finalize()[..16])
}

fn unix_seconds(timestamp_ms: i64) -> Result<u64> {
    u64::try_from(timestamp_ms / 1000).context("a log line from before 1970")
}

/// Members seen using the system, and when they last did, as Unix seconds.
type Active = BTreeMap<String, u64>;

/// Count one log line, unless it is one that isn't counted.
fn count_line(
    batch: &LogBatch,
    line: &LogLine,
    increments: &mut Increments,
    active: &mut Active,
) -> Result<bool> {
    if batch.log_group == ses_events::LOG_GROUP {
        // The parser's own error can quote the line, which has an address in it.
        let event: SesEvent =
            serde_json::from_str(&line.message).context("not an SES event as we know it")?;
        let Some((kind, outcome)) = event.counted() else {
            return Ok(false);
        };
        increments.count(&EMAIL_EVENTS, email_event_labels(&kind, outcome), 1.0);
        return Ok(true);
    }
    match serde_json::from_str(&line.message)? {
        Counted::ApiRequest(request) => request.count(source(&batch.log_group), increments),
        Counted::Metric(event) => {
            count_event(&event, increments);
            if let Some(person_id) = active_member(&event) {
                let at = active.entry(person_id.to_owned()).or_default();
                *at = unix_seconds(line.timestamp)?.max(*at);
            }
        }
    }
    Ok(true)
}

/// Count a batch's lines, returning how many counted.
pub async fn ingest<D: db::MetricStore>(db: &D, event: &LogsEvent) -> Result<usize> {
    let batch = decode(event)?;
    let mut increments = Increments::default();
    let mut active = Active::new();
    let mut counted = 0;
    let mut newest_ms = 0;
    for line in batch.lines() {
        match count_line(&batch, line, &mut increments, &mut active) {
            Ok(false) => {}
            Ok(true) => {
                counted += 1;
                newest_ms = newest_ms.max(line.timestamp);
            }
            // The ID finds the line in CloudWatch; its text isn't repeated here.
            Err(e) => tracing::error!(log_event_id = line.id, "Skipping a log line: {e}"),
        }
    }
    if counted == 0 {
        return Ok(0);
    }
    let labels = labels(&[("source", source(&batch.log_group))]);
    increments.count(&INGESTED, labels, counted as f64);
    // First, since repeating it does no harm.
    for (person_id, at) in &active {
        db.record_member_activity(person_id, *at)
            .await
            .context("recording a member's activity")?;
    }
    let at = unix_seconds(newest_ms)?;
    db.add_metrics(&batch_token(&batch), &increments.into_rows(), at)
        .await
        .context("storing metrics")?;
    Ok(counted)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(changes: serde_json::Value) -> ApiRequest {
        let mut event: serde_json::Value =
            serde_json::from_str(&crate::telemetry::example_event_json()).unwrap();
        for (key, value) in changes.as_object().unwrap() {
            event[key] = value.clone();
        }
        serde_json::from_value(event).unwrap()
    }

    #[test]
    fn a_result_says_whose_fault_it_was() {
        use serde_json::json;
        for (changes, expected) in [
            (json!({}), "ok"),
            (json!({"status": 400}), "client_error"),
            (json!({"status": 500}), "server_error"),
            (
                json!({"status": 401, "auth_outcome": "rejected"}),
                "auth_rejected",
            ),
            (
                json!({"status": 401, "auth_outcome": "clock_skew"}),
                "clock_skew",
            ),
            (
                json!({"status": 503, "auth_outcome": "unavailable"}),
                "server_error",
            ),
            (
                json!({"graphql_error_count": 1, "graphql_error_codes": "NOT_FOUND"}),
                "graphql_error",
            ),
            (
                json!({"graphql_error_count": 2, "graphql_error_codes": "INTERNAL,NOT_FOUND"}),
                "server_error",
            ),
        ] {
            assert_eq!(request(changes.clone()).result(), expected, "{changes}");
        }
    }

    #[test]
    fn an_operation_name_is_believed_only_from_someone_signed_in() {
        use serde_json::json;
        let operation = |name: &str, auth: &str, codes: &str| {
            request(json!({
                "operation_name": name, "auth_outcome": auth, "graphql_error_codes": codes,
            }))
            .operation()
            .to_owned()
        };
        assert_eq!(operation("MembersListQuery", "ok", ""), "MembersListQuery");
        assert_eq!(operation("MembersListQuery", "none", ""), "other");
        assert_eq!(operation("MembersListQuery", "rejected", ""), "other");
        assert_eq!(operation("VerifyAuthCode", "none", ""), "VerifyAuthCode");
        assert_eq!(operation("oauth:token", "none", ""), "oauth:token");
        assert_eq!(
            operation("mcp:tools/call:list_members", "ok", ""),
            "mcp:tools/call:list_members"
        );
        assert_eq!(operation("unknown", "none", ""), "unknown");
        // Signed in, but not one of ours.
        assert_eq!(operation("Nope", "ok", "INVALID_DOCUMENT"), "other");
        assert_eq!(operation("a b", "ok", ""), "other");
        assert_eq!(operation(&"a".repeat(81), "ok", ""), "other");
    }

    /// A renamed operation would silently become `other`.
    #[test]
    fn the_public_operations_are_ones_the_web_app_sends() {
        fn sources(dir: &std::path::Path, out: &mut String) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    if path.file_name().unwrap() != "__generated__" {
                        sources(&path, out);
                    }
                } else if path.extension().is_some_and(|e| e == "ts" || e == "tsx") {
                    out.push_str(&std::fs::read_to_string(&path).unwrap());
                }
            }
        }
        let mut web = String::new();
        sources(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../web/src"),
            &mut web,
        );
        for name in PUBLIC_OPERATIONS {
            assert!(
                web.contains(&format!("query {name}")) || web.contains(&format!("mutation {name}")),
                "no page sends {name}"
            );
        }
    }
}

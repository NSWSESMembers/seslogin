use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use async_graphql::parser::types::{DocumentOperations, OperationType};
use async_graphql::{Request, ServerError, Value};
use serde::Serialize;

use crate::auth::{self, AuthError, AuthInfo, CallerType};
use crate::request_metrics::{self, RequestMetrics};

/// Placeholder used for telemetry dimensions with no known value.
const UNKNOWN: &str = "unknown";

/// The kind of GraphQL operation a request is executing, used as a telemetry dimension.
///
/// The string forms are a stable log contract: CloudWatch Logs Insights queries and metric
/// filters match on them, so renaming a variant's string changes what those queries return.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OperationKind {
    Query,
    Mutation,
    Subscription,
    /// The operation couldn't be identified — see [`extract_operation_context`].
    #[default]
    Unknown,
}

impl OperationKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Query => "query",
            Self::Mutation => "mutation",
            Self::Subscription => "subscription",
            Self::Unknown => UNKNOWN,
        }
    }
}

impl std::fmt::Display for OperationKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl From<OperationType> for OperationKind {
    fn from(ty: OperationType) -> Self {
        match ty {
            OperationType::Query => Self::Query,
            OperationType::Mutation => Self::Mutation,
            OperationType::Subscription => Self::Subscription,
        }
    }
}

/// Which GraphQL operation a request is executing, used as telemetry dimensions.
#[derive(Debug, PartialEq, Eq)]
pub struct OperationContext {
    pub operation_type: OperationKind,
    /// `None` for an anonymous operation, or when the operation can't be identified.
    pub operation_name: Option<String>,
}

impl OperationContext {
    fn unidentified(operation_name: Option<String>) -> Self {
        Self {
            operation_type: OperationKind::Unknown,
            operation_name,
        }
    }
}

/// Identify the operation a request will execute.
///
/// This defers to async-graphql's own parser instead of inspecting the query text, and mirrors
/// the executor's operation-selection rules ([`async_graphql::Schema::execute`]) so telemetry
/// names the operation that actually runs. Where the executor would fail to select one — an
/// unparseable document, an unknown operation name, an ambiguous choice — the type is reported
/// as `"unknown"` rather than guessed at.
///
/// The parse is cached on the `Request` and reused by the executor, so this adds no parsing work.
pub fn extract_operation_context(req: &mut Request) -> OperationContext {
    let requested_name = req.operation_name.clone();

    let Ok(document) = req.parsed_query() else {
        // Unparseable, so execution will reject it too. Keep the client's claimed name.
        return OperationContext::unidentified(requested_name);
    };

    match (&document.operations, requested_name) {
        // Exactly one anonymous operation: `query { .. }`, `mutation { .. }`, or the shorthand
        // selection set `{ .. }`, which is implicitly a query.
        (DocumentOperations::Single(operation), None) => OperationContext {
            operation_type: operation.node.ty.into(),
            operation_name: None,
        },
        // Naming an operation in a document whose only operation is anonymous is an error
        // ("Unknown operation named ..."), so don't report a type for it.
        (DocumentOperations::Single(_), Some(name)) => OperationContext::unidentified(Some(name)),
        // The document names its operations and the client chose one.
        (DocumentOperations::Multiple(operations), Some(name)) => {
            match operations.get(name.as_str()) {
                Some(operation) => OperationContext {
                    operation_type: operation.node.ty.into(),
                    operation_name: Some(name),
                },
                None => OperationContext::unidentified(Some(name)),
            }
        }
        // A lone named operation is unambiguous even when the client didn't choose.
        (DocumentOperations::Multiple(operations), None) if operations.len() == 1 => {
            let (name, operation) = operations.iter().next().expect("length checked above");
            OperationContext {
                operation_type: operation.node.ty.into(),
                operation_name: Some(name.to_string()),
            }
        }
        // Several operations and no choice; execution fails with "Operation name required".
        (DocumentOperations::Multiple(_), None) => OperationContext::unidentified(None),
    }
}

/// Longest client-supplied string (path, operation name, client version) kept on an event.
const MAX_LABEL_CHARS: usize = 128;

fn capped(value: &str) -> String {
    value.chars().take(MAX_LABEL_CHARS).collect()
}

/// How authentication went, used as a telemetry dimension.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthOutcome {
    /// No credential was presented, or the route doesn't take one.
    #[default]
    None,
    Ok,
    /// The credential was refused.
    Rejected,
    /// A kiosk signature was refused because the device's clock is wrong.
    ClockSkew,
    /// The credential couldn't be checked (a backend error).
    Unavailable,
}

impl AuthOutcome {
    fn is_error(self) -> bool {
        match self {
            Self::None | Self::Ok => false,
            Self::Rejected | Self::ClockSkew | Self::Unavailable => true,
        }
    }
}

impl From<&AuthError> for AuthOutcome {
    fn from(e: &AuthError) -> Self {
        match e {
            AuthError::Permanent(_) => Self::Rejected,
            AuthError::ClockSkew { .. } => Self::ClockSkew,
            AuthError::Transient(_) => Self::Unavailable,
        }
    }
}

/// What is learned about a request while it is being handled, noted on its
/// [`RequestMetrics`] by the functions below. Each is a no-op outside [`observe`].
#[derive(Debug, Clone, Default)]
pub struct RequestLabels {
    operation_type: OperationKind,
    operation_name: Option<String>,
    caller_type: CallerType,
    caller_id: Option<String>,
    auth_outcome: AuthOutcome,
    /// The caller's own unit, when the kind of caller has one.
    home_location: Option<String>,
    /// Locations the caller was allowed to read or change during the request.
    locations: BTreeSet<String>,
    auth_time: Duration,
    execute_time: Duration,
    graphql_error_count: usize,
    graphql_error_codes: BTreeSet<String>,
}

impl RequestLabels {
    /// The one location the request was about: the only one it used, or the caller's own
    /// unit if it used none. `None` when it used several; see `location_count`.
    pub fn location_id(&self) -> Option<String> {
        match self.locations.len() {
            0 => self.home_location.clone(),
            1 => self.locations.first().cloned(),
            _ => None,
        }
    }
}

/// Note which GraphQL operation the request is executing.
pub fn note_operation(context: OperationContext) {
    request_metrics::with_labels(|l| {
        l.operation_type = context.operation_type;
        l.operation_name = context.operation_name.as_deref().map(capped);
    });
}

/// Note a name for a request that isn't one GraphQL operation, e.g. `oauth:token`.
pub fn note_operation_name(name: &str) {
    request_metrics::with_labels(|l| l.operation_name = Some(capped(name)));
}

/// Note who made the request, once authenticated.
pub fn note_caller(auth: &AuthInfo) {
    let (caller_type, caller_id) = auth::caller_info(Some(auth));
    let home_location = match auth {
        AuthInfo::Session { location, .. } => Some(location.clone()),
        AuthInfo::Member { location_id, .. } => Some(location_id.clone()),
        AuthInfo::User { .. } | AuthInfo::ApiToken { .. } | AuthInfo::PeriodLink { .. } => None,
    };
    request_metrics::with_labels(|l| {
        l.home_location = home_location;
        l.caller_type = caller_type;
        l.caller_id = Some(caller_id);
        l.auth_outcome = AuthOutcome::Ok;
    });
}

/// Note that authentication failed. Only the kind of failure goes on the event; callers log
/// the reason themselves.
pub fn note_auth_error(error: &AuthError) {
    request_metrics::with_labels(|l| l.auth_outcome = error.into());
}

/// Note a location the caller was found to have access to. The access checks in
/// `graphql::auth` call this, so resolvers don't need to.
pub fn note_location(location_id: &str) {
    request_metrics::with_labels(|l| {
        if !l.locations.contains(location_id) {
            l.locations.insert(location_id.to_owned());
        }
    });
}

/// Note a response's GraphQL errors, at any depth. An MCP tool may execute several documents,
/// so this accumulates.
pub fn note_graphql_errors(errors: &[ServerError]) {
    if errors.is_empty() {
        return;
    }
    request_metrics::with_labels(|l| {
        l.graphql_error_count += errors.len();
        for error in errors {
            let code = match error.extensions.as_ref().and_then(|e| e.get("code")) {
                Some(Value::String(code)) => code.as_str(),
                // Resolver errors always carry a code, so this one is the document's:
                // it didn't parse or validate.
                _ => "INVALID_DOCUMENT",
            };
            l.graphql_error_codes.insert(code.to_owned());
        }
    });
}

/// Await `auth`, counting its time as the request's authentication time.
pub async fn time_auth<T>(auth: impl Future<Output = T>) -> T {
    let start = Instant::now();
    let output = auth.await;
    request_metrics::with_labels(|l| l.auth_time += start.elapsed());
    output
}

/// Await `execute`, counting its time as GraphQL execution time.
pub async fn time_execute<T>(execute: impl Future<Output = T>) -> T {
    let start = Instant::now();
    let output = execute.await;
    request_metrics::with_labels(|l| l.execute_time += start.elapsed());
    output
}

/// The parts of an HTTP request that go on its event. Never the query string, client IP or any
/// credential: the event is sent to a third party, Honeycomb (`infra/honeycomb.tf`).
#[derive(Debug, Clone, Default)]
pub struct HttpRequestInfo {
    pub method: String,
    pub path: String,
    pub request_bytes: usize,
    pub client_version: Option<String>,
    /// The Lambda request ID, which finds the request's other log lines.
    pub request_id: Option<String>,
    /// Whether this is the first request this process has handled.
    pub cold_start: bool,
}

/// The parts of an HTTP response that go on its event.
#[derive(Debug, Clone, Copy)]
pub struct HttpResponseInfo {
    pub status: u16,
    /// `None` where the server can't tell without consuming the body.
    pub response_bytes: Option<usize>,
}

/// Run `handler` for one HTTP request, then log what it did.
///
/// Everything the handler awaits runs inside one [`METRICS`](request_metrics::METRICS) scope,
/// authentication included, so every DynamoDB call is counted. Two lines are written:
///   1. A slim CloudWatch Embedded Metrics Format (EMF) line carrying just four dimensionless
///      counters (request success/failure + query/mutation failures). On Lambda the log agent
///      extracts these as real CloudWatch metrics, kept minimal to control metric cost.
///   2. An `api_request` event ([`RequestEvent`]) with the detailed, high-cardinality fields,
///      for CloudWatch Logs Insights and Honeycomb.
pub async fn observe<T>(
    http: HttpRequestInfo,
    handler: impl Future<Output = T>,
    describe: impl FnOnce(&T) -> HttpResponseInfo,
) -> T {
    let start = Instant::now();
    let metrics = Arc::new(RequestMetrics::default());
    let output = request_metrics::METRICS
        .scope(metrics.clone(), handler)
        .await;
    RequestEvent::new(&http, describe(&output), &metrics, start.elapsed()).emit();
    output
}

/// One in this many ordinary requests is sent to Honeycomb.
const ORDINARY_SAMPLE_RATE: u32 = 4;

/// A request slower than this is always sent.
const SLOW_MS: f64 = 1000.0;

/// A request that makes this many DynamoDB calls, or consumes this many read and write units,
/// is always sent. About 1 in 70 requests did when these were chosen.
const HEAVY_DDB_CALLS: u64 = 20;
const HEAVY_DDB_UNITS: f64 = 50.0;

/// Why a request is, or isn't, always sent to Honeycomb: the first of these that applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum SampleReason {
    /// The credential was refused or couldn't be checked.
    AuthError,
    /// A 4xx or 5xx status, or any GraphQL error.
    Error,
    Slow,
    HeavyDynamodb,
    /// Anything but a GraphQL query: mutations, MCP, OAuth.
    NotAQuery,
    /// None of the above, so only a sample is sent.
    Ordinary,
}

impl SampleReason {
    /// The event stands for this many requests like it.
    fn rate(self) -> u32 {
        match self {
            Self::Ordinary => ORDINARY_SAMPLE_RATE,
            _ => 1,
        }
    }
}

/// The `api_request` event: one flat JSON line per request.
///
/// Every request is logged, but only those with `sampled` true go on to Honeycomb: the
/// subscription filter in `infra/honeycomb.tf` matches on it.
///
/// Written straight to stdout rather than through `tracing`, whose JSON format nests the fields
/// and repeats the Lambda span twice per line. Field names are a stable contract: the CloudWatch
/// dashboard (`infra/monitoring.tf`) and Honeycomb query them.
#[derive(Debug, Serialize)]
pub struct RequestEvent {
    timestamp: String,
    level: &'static str,
    log_type: &'static str,
    /// The Lambda function serving the request, which tells the environments apart.
    service: String,
    version: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    request_id: Option<String>,
    cold_start: bool,
    method: String,
    path: String,
    status: u16,
    request_bytes: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    response_bytes: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    client_version: Option<String>,
    operation_type: &'static str,
    operation_name: String,
    caller_type: &'static str,
    caller_id: String,
    auth_outcome: AuthOutcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    location_id: Option<String>,
    location_count: usize,
    latency_ms: f64,
    auth_ms: f64,
    execute_ms: f64,
    graphql_error_count: usize,
    /// Distinct error codes, comma-separated: the event stays flat.
    #[serde(skip_serializing_if = "String::is_empty")]
    graphql_error_codes: String,
    query_failures: u64,
    mutation_failures: u64,
    rru: f64,
    wru: f64,
    /// Successful calls only; one that fails consumes no capacity and isn't counted.
    ddb_calls: u64,
    ddb_read_calls: u64,
    ddb_write_calls: u64,
    /// GraphQL fields resolved, plain struct fields included: async-graphql doesn't tell them
    /// apart from resolvers that do work.
    resolver_count: u64,
    /// `ParentType.field` of the field whose own resolver, without its sub-fields, took longest.
    #[serde(skip_serializing_if = "Option::is_none")]
    slowest_resolver: Option<String>,
    slowest_resolver_ms: f64,
    sampled: bool,
    sample_reason: SampleReason,
    /// How many requests the event stands for. `crate::honeycomb` passes it on as the sample
    /// rate, which Honeycomb multiplies counts by.
    #[serde(rename = "SampleRate")]
    sample_rate: u32,
}

fn millis(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

impl RequestEvent {
    fn new(
        http: &HttpRequestInfo,
        response: HttpResponseInfo,
        metrics: &RequestMetrics,
        latency: Duration,
    ) -> Self {
        let labels = metrics.labels();
        let resolvers = metrics.resolvers();
        let or_unknown = |v: Option<String>| v.unwrap_or_else(|| UNKNOWN.to_owned());
        let mut event = Self {
            timestamp: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            level: "INFO",
            log_type: "api_request",
            service: std::env::var("AWS_LAMBDA_FUNCTION_NAME").unwrap_or_else(|_| "local".into()),
            version: crate::environment::GIT_REV,
            request_id: http.request_id.clone(),
            cold_start: http.cold_start,
            method: http.method.clone(),
            path: capped(&http.path),
            status: response.status,
            request_bytes: http.request_bytes,
            response_bytes: response.response_bytes,
            client_version: http.client_version.as_deref().map(capped),
            location_id: labels.location_id(),
            location_count: labels.locations.len(),
            operation_type: labels.operation_type.as_str(),
            operation_name: or_unknown(labels.operation_name),
            caller_type: labels.caller_type.as_str(),
            caller_id: or_unknown(labels.caller_id),
            auth_outcome: labels.auth_outcome,
            latency_ms: millis(latency),
            auth_ms: millis(labels.auth_time),
            execute_ms: millis(labels.execute_time),
            graphql_error_count: labels.graphql_error_count,
            graphql_error_codes: Vec::from_iter(labels.graphql_error_codes).join(","),
            query_failures: metrics.query_failures(),
            mutation_failures: metrics.mutation_failures(),
            rru: metrics.read_units(),
            wru: metrics.write_units(),
            ddb_calls: metrics.ddb_calls(),
            ddb_read_calls: metrics.ddb_read_calls(),
            ddb_write_calls: metrics.ddb_write_calls(),
            resolver_count: resolvers.count,
            slowest_resolver: resolvers.slowest,
            slowest_resolver_ms: millis(resolvers.slowest_time),
            sampled: true,
            sample_reason: SampleReason::Ordinary,
            sample_rate: 1,
        };
        event.sample_reason = event.reason_to_sample();
        event.sample_rate = event.sample_reason.rate();
        event.sampled = rand::random_ratio(1, event.sample_rate);
        event
    }

    fn reason_to_sample(&self) -> SampleReason {
        if self.auth_outcome.is_error() {
            SampleReason::AuthError
        } else if self.status >= 400 || self.graphql_error_count > 0 {
            SampleReason::Error
        } else if self.latency_ms > SLOW_MS {
            SampleReason::Slow
        } else if self.ddb_calls >= HEAVY_DDB_CALLS || self.rru + self.wru >= HEAVY_DDB_UNITS {
            SampleReason::HeavyDynamodb
        } else if self.operation_type != OperationKind::Query.as_str() {
            SampleReason::NotAQuery
        } else {
            SampleReason::Ordinary
        }
    }

    fn emit(&self) {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        println!(
            "{}",
            serde_json::to_string(&self.emf_line(ts))
                .expect("EMF line is plain integers and static strings; cannot fail to serialize")
        );
        println!(
            "{}",
            serde_json::to_string(self)
                .expect("event is plain strings and numbers; cannot fail to serialize")
        );
    }

    fn emf_line(&self, timestamp_ms: u128) -> EmfLine {
        let success = self.status < 500;
        EmfLine {
            aws: EmfMetadata {
                timestamp: timestamp_ms,
                cloud_watch_metrics: [MetricDirective {
                    namespace: METRIC_NAMESPACE,
                    dimensions: [[]],
                    metrics: METRIC_NAMES.map(|name| MetricDefinition {
                        name,
                        unit: "Count",
                    }),
                }],
            },
            request_success: u8::from(success),
            request_failure: u8::from(!success),
            query_failure: self.query_failures,
            mutation_failure: self.mutation_failures,
        }
    }
}

const METRIC_NAMESPACE: &str = "Seslogin/API";

/// Metric names declared in the EMF directive. These must stay identical to the
/// corresponding value keys on [`EmfLine`] — CloudWatch drops any declared metric whose
/// name has no matching top-level key. `emf_line_declares_every_metric_value` guards this.
const METRIC_NAMES: [&str; 4] = [
    "RequestSuccess",
    "RequestFailure",
    "QueryFailure",
    "MutationFailure",
];

/// One CloudWatch Embedded Metrics Format log line: the `_aws` directive describing which
/// metrics this line carries, alongside the metric values themselves as top-level keys.
/// Field order is significant only for readability — CloudWatch matches by key name.
#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct EmfLine {
    #[serde(rename = "_aws")]
    aws: EmfMetadata,
    request_success: u8,
    request_failure: u8,
    query_failure: u64,
    mutation_failure: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct EmfMetadata {
    /// Milliseconds since the Unix epoch.
    timestamp: u128,
    cloud_watch_metrics: [MetricDirective; 1],
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct MetricDirective {
    namespace: &'static str,
    /// A single empty dimension set: the metrics are aggregated without dimensions, which
    /// keeps metric cardinality (and cost) fixed regardless of traffic shape.
    dimensions: [[&'static str; 0]; 1],
    metrics: [MetricDefinition; METRIC_NAMES.len()],
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct MetricDefinition {
    name: &'static str,
    unit: &'static str,
}

/// A failure of a top-level GraphQL query/mutation field. `emit()` writes it as a structured
/// `graphql_error` log line.
pub struct GraphQlFieldError<'a> {
    pub operation_type: OperationKind,
    /// `field` and `parent_type` together identify the GraphQL node that failed.
    pub field: &'a str,
    pub parent_type: &'a str,
    pub caller_type: CallerType,
    pub caller_id: &'a str,
    pub error: &'a str,
    /// Machine-readable classification (`NOT_FOUND`, `FORBIDDEN`,
    /// `UNAUTHENTICATED`, `CONFLICT`, `INTERNAL`) — lets alarms and Logs Insights
    /// queries separate expected failures from ones that need attention, which the
    /// message text alone can't do.
    pub code: &'a str,
}

impl GraphQlFieldError<'_> {
    pub fn emit(&self) {
        tracing::warn!(
            log_type = "graphql_error",
            operation_type = self.operation_type.as_str(),
            field = self.field,
            parent_type = self.parent_type,
            caller_type = self.caller_type.as_str(),
            caller_id = self.caller_id,
            error = self.error,
            code = self.code,
            "graphql field error",
        );
    }
}

/// An event as it is logged, for testing what reads the log.
#[cfg(test)]
pub(crate) fn example_event_json() -> String {
    let response = HttpResponseInfo {
        status: 200,
        response_bytes: Some(20),
    };
    let event = RequestEvent::new(
        &HttpRequestInfo::default(),
        response,
        &RequestMetrics::default(),
        Duration::from_millis(12),
    );
    serde_json::to_string(&event).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::request_metrics::DdbCallKind;
    use OperationKind::{Mutation, Query, Subscription, Unknown};

    type Identified = (OperationKind, Option<String>);

    /// `(operation_type, operation_name)` for a query with no explicit `operationName`.
    fn context_of(query: &str) -> Identified {
        let mut req = Request::new(query);
        let context = extract_operation_context(&mut req);
        (context.operation_type, context.operation_name)
    }

    /// As [`context_of`], for a request that names the operation to run.
    fn context_of_named(query: &str, operation_name: &str) -> Identified {
        let mut req = Request::new(query).operation_name(operation_name);
        let context = extract_operation_context(&mut req);
        (context.operation_type, context.operation_name)
    }

    fn named(operation_type: OperationKind, name: &str) -> Identified {
        (operation_type, Some(name.to_owned()))
    }

    #[test]
    fn identifies_anonymous_operations() {
        // A shorthand selection set is implicitly a query.
        assert_eq!(context_of("{ viewer { id } }"), (Query, None));
        assert_eq!(context_of("query { viewer { id } }"), (Query, None));
        assert_eq!(context_of("mutation { checkIn { id } }"), (Mutation, None));
    }

    #[test]
    fn identifies_named_operations() {
        assert_eq!(
            context_of("query Viewer { viewer { id } }"),
            named(Query, "Viewer")
        );
        assert_eq!(
            context_of("mutation CheckIn { checkIn { id } }"),
            named(Mutation, "CheckIn")
        );
        assert_eq!(
            context_of("subscription Ticks { ticks { at } }"),
            named(Subscription, "Ticks")
        );
    }

    /// Variable definitions used to be spliced into the name, yielding `"Viewer($id:"`.
    #[test]
    fn variable_definitions_are_not_part_of_the_name() {
        assert_eq!(
            context_of("query Viewer($id: ID!) { viewer(id: $id) { id } }"),
            named(Query, "Viewer")
        );
        assert_eq!(
            context_of("query Viewer($id:ID!,$n:Int){ viewer { id } }"),
            named(Query, "Viewer")
        );
        // No space between the name and its selection set.
        assert_eq!(
            context_of("query Viewer{ viewer { id } }"),
            named(Query, "Viewer")
        );
    }

    /// Whitespace-splitting saw `"mutation{"` as a single unrecognised token.
    #[test]
    fn identifies_operations_without_separating_whitespace() {
        assert_eq!(context_of("mutation{ checkIn { id } }"), (Mutation, None));
        assert_eq!(context_of("query{ viewer { id } }"), (Query, None));
    }

    /// A leading comment or a leading fragment used to make the whole document unrecognisable.
    #[test]
    fn identifies_operations_after_leading_comments_and_fragments() {
        assert_eq!(
            context_of("# fetch the viewer\nquery Viewer { viewer { id } }"),
            named(Query, "Viewer")
        );
        assert_eq!(
            context_of("fragment F on Person { id }\nquery Viewer { viewer { ...F } }"),
            named(Query, "Viewer")
        );
        assert_eq!(
            context_of("\n\n  \tquery Viewer { viewer { id } }"),
            named(Query, "Viewer")
        );
    }

    #[test]
    fn explicit_operation_name_selects_from_a_multi_operation_document() {
        let document = "query A { a } mutation B { b }";
        assert_eq!(context_of_named(document, "A"), named(Query, "A"));
        assert_eq!(context_of_named(document, "B"), named(Mutation, "B"));
    }

    /// The name the client asked for wins over the sole operation's own name, matching the
    /// executor: it rejects a mismatch rather than running the only operation present.
    #[test]
    fn unknown_operation_name_is_not_identified() {
        assert_eq!(
            context_of_named("query A { a } mutation B { b }", "C"),
            named(Unknown, "C")
        );
        // The document's only operation is anonymous, so no name can match it.
        assert_eq!(
            context_of_named("query { viewer { id } }", "A"),
            named(Unknown, "A")
        );
    }

    /// A single named operation is unambiguous, so the executor runs it without being told to.
    #[test]
    fn a_lone_named_operation_needs_no_explicit_choice() {
        assert_eq!(
            context_of("query Viewer { viewer { id } }"),
            named(Query, "Viewer")
        );
    }

    /// Several operations and no choice: the executor fails with "Operation name required".
    #[test]
    fn an_ambiguous_document_is_not_identified() {
        assert_eq!(context_of("query A { a } query B { b }"), (Unknown, None));
    }

    #[test]
    fn unparseable_documents_are_not_identified() {
        assert_eq!(context_of("query Viewer { viewer {"), (Unknown, None));
        assert_eq!(context_of(""), (Unknown, None));
        assert_eq!(context_of("not graphql at all"), (Unknown, None));
        // A claimed name is still worth recording when the document won't parse.
        assert_eq!(
            context_of_named("query Viewer { viewer {", "Viewer"),
            named(Unknown, "Viewer")
        );
    }

    /// The parse is cached on the request, so the executor doesn't repeat it.
    #[test]
    fn parsing_is_cached_on_the_request() {
        let mut req = Request::new("query Viewer { viewer { id } }");
        extract_operation_context(&mut req);
        assert!(req.parsed_query().is_ok());
    }

    fn event(status: u16, metrics: &RequestMetrics) -> RequestEvent {
        let http = HttpRequestInfo {
            method: "POST".into(),
            path: "/graphql".into(),
            request_bytes: 10,
            ..Default::default()
        };
        let response = HttpResponseInfo {
            status,
            response_bytes: Some(20),
        };
        RequestEvent::new(&http, response, metrics, Duration::from_millis(12))
    }

    fn emf_json(status: u16, query_failures: u64, mutation_failures: u64) -> String {
        let metrics = RequestMetrics::default();
        (0..query_failures).for_each(|_| metrics.incr_query_failure());
        (0..mutation_failures).for_each(|_| metrics.incr_mutation_failure());
        serde_json::to_string(&event(status, &metrics).emf_line(1_700_000_000_000)).unwrap()
    }

    fn event_json(metrics: &RequestMetrics) -> serde_json::Value {
        serde_json::to_value(event(200, metrics)).unwrap()
    }

    /// A request that returns before authenticating or parsing anything still gets an event.
    #[test]
    fn an_unlabelled_request_is_unidentified_and_unauthenticated() {
        let json = event_json(&RequestMetrics::default());
        assert_eq!(json["log_type"], "api_request");
        assert_eq!(json["path"], "/graphql");
        assert_eq!(json["response_bytes"], 20);
        assert_eq!(json["operation_type"], "unknown");
        assert_eq!(json["operation_name"], "unknown");
        assert_eq!(json["caller_type"], "unauthenticated");
        assert_eq!(json["caller_id"], "unknown");
        assert_eq!(json["auth_outcome"], "none");
        assert_eq!(json["ddb_calls"], 0);
        assert_eq!(json["latency_ms"], 12.0);
    }

    /// CloudWatch filters and Honeycomb columns both want top-level scalars.
    #[test]
    fn the_event_is_flat() {
        for (key, value) in event_json(&RequestMetrics::default()).as_object().unwrap() {
            assert!(!value.is_object() && !value.is_array(), "{key} is nested");
        }
    }

    #[tokio::test]
    async fn labels_noted_while_handling_reach_the_event() {
        let metrics = Arc::new(RequestMetrics::default());
        request_metrics::METRICS
            .scope(metrics.clone(), async {
                note_operation(OperationContext {
                    operation_type: Mutation,
                    operation_name: Some("x".repeat(1000)),
                });
                note_caller(&AuthInfo::PeriodLink {
                    period_id: "p1".into(),
                });
                let mut coded = ServerError::new("secret detail", None);
                coded
                    .extensions
                    .get_or_insert_with(Default::default)
                    .set("code", "FORBIDDEN");
                note_graphql_errors(&[coded.clone(), ServerError::new("secret detail", None)]);
                note_graphql_errors(&[coded]);
            })
            .await;
        metrics.record("get", DdbCallKind::Read, 2.5, 0.0);
        metrics.record("get", DdbCallKind::Read, 0.0, 0.0);
        metrics.record("put", DdbCallKind::Write, 0.0, 1.5);

        let json = event_json(&metrics);
        assert_eq!(json["operation_type"], "mutation");
        assert_eq!(json["operation_name"], "x".repeat(MAX_LABEL_CHARS));
        assert_eq!(json["caller_type"], "period_link");
        assert_eq!(json["caller_id"], "p1");
        assert_eq!(json["auth_outcome"], "ok");
        assert_eq!(json["graphql_error_count"], 3);
        assert_eq!(json["graphql_error_codes"], "FORBIDDEN,INVALID_DOCUMENT");
        assert!(!json.to_string().contains("secret detail"));
        assert_eq!(json["rru"], 2.5);
        assert_eq!(json["wru"], 1.5);
        assert_eq!(json["ddb_calls"], 3);
        assert_eq!(json["ddb_read_calls"], 2);
        assert_eq!(json["ddb_write_calls"], 1);
    }

    async fn event_after(handler: impl Future<Output = ()>) -> serde_json::Value {
        let metrics = Arc::new(RequestMetrics::default());
        request_metrics::METRICS
            .scope(metrics.clone(), handler)
            .await;
        event_json(&metrics)
    }

    #[tokio::test]
    async fn the_location_is_the_one_used_else_the_callers_own() {
        let kiosk = AuthInfo::Session {
            id: "s1".into(),
            location: "home".into(),
        };

        let json = event_after(async { note_caller(&kiosk) }).await;
        assert_eq!(json["location_id"], "home");
        assert_eq!(json["location_count"], 0);

        let json = event_after(async {
            note_caller(&kiosk);
            note_location("a");
            note_location("a");
        })
        .await;
        assert_eq!(json["location_id"], "a");
        assert_eq!(json["location_count"], 1);

        // Naming one of several would be a guess.
        let json = event_after(async {
            note_caller(&kiosk);
            note_location("a");
            note_location("b");
        })
        .await;
        assert_eq!(json.get("location_id"), None);
        assert_eq!(json["location_count"], 2);
    }

    #[tokio::test]
    async fn phases_are_timed_separately_and_accumulate() {
        let json = event_after(async {
            time_auth(async {}).await;
            for _ in 0..2 {
                time_execute(async { std::thread::sleep(Duration::from_millis(2)) }).await;
            }
        })
        .await;
        assert!(json["execute_ms"].as_f64().unwrap() >= 4.0);
        assert!(json["auth_ms"].as_f64().unwrap() < json["execute_ms"].as_f64().unwrap());
    }

    /// Error text can quote database contents, so only the kind of failure is recorded.
    #[tokio::test]
    async fn an_auth_failure_records_its_kind_but_not_its_message() {
        let metrics = Arc::new(RequestMetrics::default());
        request_metrics::METRICS
            .scope(metrics.clone(), async {
                note_auth_error(&AuthError::Transient("secret detail".into()));
            })
            .await;
        let json = event_json(&metrics);
        assert_eq!(json["auth_outcome"], "unavailable");
        assert!(!json.to_string().contains("secret detail"));
    }

    /// The reason an otherwise ordinary query gets once `change` is made to its event.
    fn reason_after(change: impl FnOnce(&mut RequestEvent)) -> SampleReason {
        let mut event = event(200, &RequestMetrics::default());
        event.operation_type = Query.as_str();
        change(&mut event);
        event.reason_to_sample()
    }

    #[test]
    fn only_ordinary_queries_are_sampled() {
        use SampleReason::*;
        assert_eq!(reason_after(|_| ()), Ordinary);
        assert_eq!(reason_after(|e| e.latency_ms = 1000.0), Ordinary);
        assert_eq!(reason_after(|e| e.latency_ms = 1000.1), Slow);
        assert_eq!(reason_after(|e| e.status = 500), Error);
        assert_eq!(reason_after(|e| e.status = 400), Error);
        assert_eq!(reason_after(|e| e.graphql_error_count = 1), Error);
        for outcome in [
            AuthOutcome::Rejected,
            AuthOutcome::ClockSkew,
            AuthOutcome::Unavailable,
        ] {
            assert_eq!(reason_after(|e| e.auth_outcome = outcome), AuthError);
        }
        assert_eq!(reason_after(|e| e.auth_outcome = AuthOutcome::Ok), Ordinary);
        assert_eq!(reason_after(|e| e.ddb_calls = 20), HeavyDynamodb);
        assert_eq!(reason_after(|e| e.rru = 50.0), HeavyDynamodb);
        for kind in [Mutation, Unknown] {
            assert_eq!(
                reason_after(|e| e.operation_type = kind.as_str()),
                NotAQuery
            );
        }
    }

    /// Each sent event's rate has to match how often its kind is sent, or Honeycomb's counts
    /// are wrong.
    #[test]
    fn events_are_sent_as_often_as_their_rate_says() {
        let metrics = Arc::new(RequestMetrics::default());
        request_metrics::METRICS.sync_scope(metrics.clone(), || {
            note_operation(OperationContext {
                operation_type: Query,
                operation_name: None,
            })
        });
        let events = Vec::from_iter((0..4000).map(|_| event(200, &metrics)));
        assert!(events.iter().all(|e| e.sample_rate == 4));
        let sent = events.iter().filter(|e| e.sampled).count();
        assert!((800..1200).contains(&sent), "sent {sent} of 4000");

        let failed = Vec::from_iter((0..100).map(|_| event(500, &metrics)));
        assert!(failed.iter().all(|e| e.sampled && e.sample_rate == 1));
    }

    /// The subscription filter (`infra/honeycomb.tf`) and Honeycomb read these.
    #[test]
    fn sampling_fields_keep_their_names() {
        let json = event_json(&RequestMetrics::default());
        assert_eq!(json["sampled"], true);
        assert_eq!(json["SampleRate"], 1);
        assert_eq!(json["sample_reason"], "not_a_query");
    }

    #[tokio::test]
    async fn observe_returns_the_handlers_output_and_scopes_metrics() {
        let seen = observe(
            HttpRequestInfo::default(),
            async { request_metrics::METRICS.try_with(|_| ()).is_ok() },
            |_| HttpResponseInfo {
                status: 200,
                response_bytes: None,
            },
        )
        .await;
        assert!(seen);
    }

    /// Pins the exact wire format the CloudWatch log agent parses. Byte-for-byte identical to
    /// the hand-built string this struct replaced.
    #[test]
    fn emf_line_matches_expected_wire_format() {
        assert_eq!(
            emf_json(200, 0, 0),
            r#"{"_aws":{"Timestamp":1700000000000,"CloudWatchMetrics":[{"Namespace":"Seslogin/API","Dimensions":[[]],"Metrics":[{"Name":"RequestSuccess","Unit":"Count"},{"Name":"RequestFailure","Unit":"Count"},{"Name":"QueryFailure","Unit":"Count"},{"Name":"MutationFailure","Unit":"Count"}]}]},"RequestSuccess":1,"RequestFailure":0,"QueryFailure":0,"MutationFailure":0}"#
        );
    }

    #[test]
    fn status_below_500_is_a_success() {
        for status in [200, 401, 404, 499] {
            let line: serde_json::Value = serde_json::from_str(&emf_json(status, 0, 0)).unwrap();
            assert_eq!(line["RequestSuccess"], 1, "status {status}");
            assert_eq!(line["RequestFailure"], 0, "status {status}");
        }
    }

    #[test]
    fn status_500_and_above_is_a_failure() {
        for status in [500, 503] {
            let line: serde_json::Value = serde_json::from_str(&emf_json(status, 0, 0)).unwrap();
            assert_eq!(line["RequestSuccess"], 0, "status {status}");
            assert_eq!(line["RequestFailure"], 1, "status {status}");
        }
    }

    #[test]
    fn failure_counts_are_carried_through() {
        let line: serde_json::Value = serde_json::from_str(&emf_json(200, 2, 3)).unwrap();
        assert_eq!(line["QueryFailure"], 2);
        assert_eq!(line["MutationFailure"], 3);
    }

    /// CloudWatch silently drops a declared metric that has no matching top-level value key,
    /// so the directive and the value keys must never drift apart.
    #[test]
    fn emf_line_declares_every_metric_value() {
        let line: serde_json::Value = serde_json::from_str(&emf_json(200, 0, 0)).unwrap();
        let object = line.as_object().unwrap();

        for name in METRIC_NAMES {
            assert!(
                object.contains_key(name),
                "declared metric {name} has no value"
            );
        }
        // Every top-level key is either the directive or a declared metric value.
        for key in object.keys() {
            assert!(
                key == "_aws" || METRIC_NAMES.contains(&key.as_str()),
                "value key {key} is not a declared metric"
            );
        }
    }
}

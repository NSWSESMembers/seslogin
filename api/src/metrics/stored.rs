//! The metrics kept in the `metric` table: what they are, how one event adds to them, and
//! showing their totals.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context as _, Result, bail};

use super::active;
use super::events::{
    Kind as PersonKind, LOGINS, LoginMethod, LoginResult, LoginSite, Method, SendResult, label,
};
use super::exposition::{Exposition, Histogram, Kind, Labels, Metric, labels};
use super::live::collected;
use super::ses_events;
use crate::db::{self, MetricIncrement, MetricRow, MetricValues};
use crate::mail::EmailKind;

pub(super) static API_REQUESTS: Metric = Metric::counter(
    "seslogin_api_requests_total",
    "API requests. `result` is ok, graphql_error (HTTP 200 with an expected error, such as NOT_FOUND), client_error (4xx), auth_rejected, clock_skew or server_error (5xx, or an INTERNAL GraphQL error).",
);
pub(super) static API_REQUEST_DURATION: Metric = Metric::histogram(
    "seslogin_api_request_duration_seconds",
    "How long API requests took to answer, authentication included.",
    &[0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0],
);
pub(super) static API_COLD_STARTS: Metric = Metric::counter(
    "seslogin_api_cold_starts_total",
    "API requests that were the first a new Lambda instance handled. The start itself is not in the request duration.",
);
pub(super) static API_DYNAMODB_UNITS: Metric = Metric::counter(
    "seslogin_api_dynamodb_units_total",
    "DynamoDB request units consumed by API requests.",
);
pub(super) static INGESTED: Metric = Metric::counter(
    "seslogin_ingested_events_total",
    "Log events counted into these metrics, by the log group they came from.",
);
pub(super) static SIGN_INS: Metric = Metric::counter(
    "seslogin_sign_ins_total",
    "Sign-ins, by unit, method (kiosk or tally) and kind (member or guest).",
);
pub(super) static SIGN_OUTS: Metric = Metric::counter(
    "seslogin_sign_outs_total",
    "Open sign-ins closed, by unit, method (kiosk, tally, admin or edit_link) and kind (member or guest).",
);
pub(super) static LOGINS_TOTAL: Metric = Metric::counter(
    "seslogin_logins_total",
    "Attempts to log in to the admin site, Tally and the member settings page, by method (code or passkey) and result (success, or why not).",
);
pub(super) static EMAILS: Metric = Metric::counter(
    "seslogin_emails_total",
    "Emails handed to Amazon SES to send, by type. `result` is accepted, or failed if SES couldn't be reached or refused it.",
);
pub(super) static EMAIL_EVENTS: Metric = Metric::counter(
    "seslogin_email_events_total",
    "What happened to emails SES accepted, by type: delivered (to the receiving server, though maybe to junk), bounced (for good), soft_bounced, complained (marked as spam), rejected, delayed or rendering_failed. One email can have several.",
);
static INGESTED_LAST: Metric = Metric::gauge(
    "seslogin_ingested_last_event_timestamp_seconds",
    "When the newest event counted from each log group happened. Old while the API is busy means the pipeline is broken.",
);

/// Every metric stored. A row of any other is one that has been removed, and not shown.
static STORED: &[&Metric] = &[
    &API_REQUESTS,
    &API_REQUEST_DURATION,
    &API_COLD_STARTS,
    &API_DYNAMODB_UNITS,
    &SIGN_INS,
    &SIGN_OUTS,
    &LOGINS_TOTAL,
    &EMAILS,
    &EMAIL_EVENTS,
    &INGESTED,
];

/// A counter's one value.
const TOTAL: &str = "total";
/// The sum of a histogram's observations. Its other values are `le_<bound>`, one per
/// bucket, named rather than numbered so that changing the bounds can't mix buckets up.
const SUM: &str = "sum";

fn bucket(bound: Option<&f64>) -> String {
    match bound {
        Some(bound) => format!("le_{bound}"),
        None => "le_inf".to_owned(),
    }
}

/// Increments, added together by series, in a fixed order.
#[derive(Default)]
pub(super) struct Increments(BTreeMap<(&'static str, Labels), MetricValues>);

impl Increments {
    fn add_value(&mut self, metric: &'static Metric, labels: Labels, name: String, amount: f64) {
        let values = self.0.entry((metric.name, labels)).or_default();
        *values.entry(name).or_insert(0.0) += amount;
    }

    pub(super) fn count(&mut self, metric: &'static Metric, labels: Labels, amount: f64) {
        debug_assert_eq!(metric.kind, Kind::Counter);
        self.add_value(metric, labels, TOTAL.to_owned(), amount);
    }

    pub(super) fn observe(&mut self, metric: &'static Metric, labels: Labels, value: f64) {
        let Kind::Histogram(bounds) = metric.kind else {
            debug_assert!(false, "{} is not a histogram", metric.name);
            return;
        };
        let bound = bounds.iter().find(|bound| value <= **bound);
        self.add_value(metric, labels.clone(), bucket(bound), 1.0);
        self.add_value(metric, labels, SUM.to_owned(), value);
    }

    pub(super) fn into_rows(self) -> Vec<MetricIncrement> {
        // Sums of floats can come out as 0.30000000000000004; a millionth is plenty.
        let tidy = |amount: f64| (amount * 1e6).round() / 1e6;
        self.0
            .into_iter()
            .map(|((metric, labels), values)| MetricIncrement {
                metric: metric.to_owned(),
                labels,
                values: values.into_iter().map(|(k, v)| (k, tidy(v))).collect(),
            })
            .collect()
    }
}

pub(super) fn attendance_labels(location_id: &str, method: Method, kind: PersonKind) -> Labels {
    labels(&[
        ("location_id", location_id),
        ("method", &label(method)),
        ("kind", &label(kind)),
    ])
}

pub(super) fn login_labels(site: LoginSite, method: LoginMethod, result: LoginResult) -> Labels {
    labels(&[
        ("site", &label(site)),
        ("method", &label(method)),
        ("result", &label(result)),
    ])
}

pub(super) fn email_labels(kind: EmailKind, result: SendResult) -> Labels {
    labels(&[("type", &label(kind)), ("result", &label(result))])
}

pub(super) fn email_event_labels(kind: &str, outcome: &str) -> Labels {
    labels(&[("type", kind), ("event", outcome)])
}

/// Add every stored metric to `out`. Series known in advance, such as every login result
/// and the kiosk sign-ins of each unit with a working kiosk, are there from the start, at
/// 0, so that the first one counts.
pub async fn collect<D: db::MetricStore>(
    db: &D,
    kiosk_units: &BTreeSet<String>,
    now: u64,
    out: &mut Exposition,
) {
    let table = db.read_metrics().await.context("reading stored metrics");
    let Some(table) = collected(out, "stored", table) else {
        return;
    };
    active::show(&table.members_last_active, now, out);
    for (site, method) in LOGINS {
        for result in method.results() {
            out.zero(&LOGINS_TOTAL, login_labels(*site, *method, *result));
        }
    }
    for kind in EmailKind::ALL {
        for result in [SendResult::Accepted, SendResult::Failed] {
            out.zero(&EMAILS, email_labels(*kind, result));
        }
        for outcome in ses_events::OUTCOMES {
            out.zero(&EMAIL_EVENTS, email_event_labels(&label(*kind), outcome));
        }
    }
    for location_id in kiosk_units {
        for kind in [PersonKind::Member, PersonKind::Guest] {
            for metric in [&SIGN_INS, &SIGN_OUTS] {
                out.zero(metric, attendance_labels(location_id, Method::Kiosk, kind));
            }
        }
    }
    for row in table.series {
        let shown = row
            .map_err(anyhow::Error::from)
            .and_then(|row| show(row, out));
        if let Err(e) = shown {
            tracing::warn!("metrics: skipping an unreadable series: {e:#}");
        }
    }
}

fn show(row: MetricRow, out: &mut Exposition) -> Result<()> {
    let Some(metric) = STORED.iter().find(|m| m.name == row.metric) else {
        return Ok(());
    };
    let value = |name: &str| row.values.get(name).copied().unwrap_or_default();
    if metric.name == INGESTED.name {
        let source = row.labels.get("source").context("no source label")?;
        out.set(
            &INGESTED_LAST,
            labels(&[("source", source)]),
            row.last_event_at as f64,
        );
    }
    match metric.kind {
        Kind::Counter => out.add(metric, row.labels.clone(), value(TOTAL)),
        Kind::Histogram(bounds) => {
            let histogram = Histogram {
                counts: bounds
                    .iter()
                    .map(Some)
                    .chain([None])
                    .map(|bound| value(&bucket(bound)))
                    .collect(),
                sum: value(SUM),
            };
            out.set_histogram(metric, row.labels.clone(), histogram);
        }
        Kind::Gauge => bail!("{} is a gauge, which can't be stored", metric.name),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_on_a_bound_is_in_that_bucket() {
        let mut increments = Increments::default();
        for seconds in [0.01, 0.0100001, 10.0, 11.0] {
            increments.observe(&API_REQUEST_DURATION, Labels::new(), seconds);
        }
        let rows = increments.into_rows();
        assert_eq!(
            rows[0].values,
            BTreeMap::from([
                ("le_0.01".to_string(), 1.0),
                ("le_0.025".to_string(), 1.0),
                ("le_10".to_string(), 1.0),
                ("le_inf".to_string(), 1.0),
                ("sum".to_string(), 21.02),
            ])
        );
    }

    #[test]
    fn stored_metrics_have_distinct_names_and_can_be_stored() {
        let names: std::collections::BTreeSet<_> = STORED.iter().map(|m| m.name).collect();
        assert_eq!(names.len(), STORED.len());
        assert!(STORED.iter().all(|m| m.kind != Kind::Gauge));
    }
}

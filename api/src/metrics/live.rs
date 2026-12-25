//! Gauges read from the database and the queues as they are now.

use std::collections::BTreeSet;

use anyhow::{Context as _, Result};
use aws_sdk_sqs::types::QueueAttributeName;

use super::exposition::{Exposition, Metric, labels};
use crate::db::{self, ListLocationsFilter, Location, Period, Session};

/// Comma-separated URLs of the queues to report on. Unset reports on none.
const QUEUE_URLS_VAR: &str = "METRICS_QUEUE_URLS";

/// After this long an open sign-in is more likely forgotten than real: the kiosk asks
/// about it, and the first "forgot to sign out" email goes out.
const FORGOTTEN_AFTER_S: u64 = 12 * 60 * 60;

const SCAN_PAGE: i32 = 1000;

static COLLECTOR_SUCCESS: Metric = Metric::gauge(
    "seslogin_collector_success",
    "Whether each part of this scrape could be read (1) or not (0). A failed part's metrics are missing.",
);
static BUILD_INFO: Metric = Metric::gauge(
    "seslogin_metrics_build_info",
    "Always 1; the commit the exporter was built from is in `revision`.",
);
static LOCATION_INFO: Metric = Metric::gauge(
    "seslogin_location_info",
    "Always 1 for each enabled unit; join on `location_id` for its name.",
);
static MEMBER_SYNC: Metric = Metric::gauge(
    "seslogin_member_sync_last_success_timestamp_seconds",
    "When the unit's members were last synced from SES.",
);
static SYNCED_MEMBERS: Metric = Metric::gauge(
    "seslogin_synced_members",
    "Members linked to SES whose primary unit this is, as of the unit's last member sync.",
);
static SIGNED_IN: Metric = Metric::gauge(
    "seslogin_signed_in",
    "People signed in now. `age` splits off those signed in over 12 hours, who have probably forgotten to sign out.",
);
static KIOSK_LAST_CONTACT: Metric = Metric::gauge(
    "seslogin_kiosk_last_contact_timestamp_seconds",
    "When each working kiosk last checked in. A healthy one on prod can go about 17 minutes between check-ins.",
);
static QUEUE_MESSAGES: Metric = Metric::gauge(
    "seslogin_queue_messages",
    "Messages in each queue: visible (waiting), in_flight (being worked on) or delayed. A `-dlq` queue holds those that failed for good.",
);

/// How many messages a queue holds, by state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueDepth {
    pub queue: String,
    pub visible: u64,
    pub in_flight: u64,
    pub delayed: u64,
}

/// Report whether a part of the scrape worked, and its value if so.
pub(super) fn collected<T>(out: &mut Exposition, collector: &str, result: Result<T>) -> Option<T> {
    let value = result
        .inspect_err(|e| tracing::error!("metrics: {collector} could not be read: {e:#}"))
        .ok();
    out.set(
        &COLLECTOR_SUCCESS,
        labels(&[("collector", collector)]),
        f64::from(u8::from(value.is_some())),
    );
    value
}

/// Add every live gauge to `out`. A part that can't be read is left out and reported in
/// `seslogin_collector_success`, rather than failing the parts that can. Returns the units
/// with a working kiosk.
pub async fn collect<D: db::Handler>(
    db: &D,
    queues: Result<Vec<QueueDepth>>,
    now: u64,
    out: &mut Exposition,
) -> BTreeSet<String> {
    out.set(
        &BUILD_INFO,
        labels(&[("revision", crate::environment::GIT_REV)]),
        1.0,
    );
    let (locations, sessions, periods) = tokio::join!(
        async {
            db.list_locations(ListLocationsFilter::EnabledOnly)
                .await
                .context("listing locations")
        },
        scan_sessions(db),
        open_periods(db),
    );
    if let Some(locations) = collected(out, "locations", locations) {
        add_locations(&locations, out);
    }
    let kiosks = collected(out, "kiosks", sessions).map(working_kiosks);
    let kiosks = kiosks.unwrap_or_default();
    add_kiosks(&kiosks, out);
    let kiosk_units = BTreeSet::from_iter(kiosks.into_iter().map(|k| k.location_id));
    if let Some(periods) = collected(out, "signed_in", periods) {
        add_signed_in(&periods, &kiosk_units, now, out);
    }
    if let Some(queues) = collected(out, "queues", queues) {
        add_queues(&queues, out);
    }
    kiosk_units
}

fn add_locations(locations: &[Location], out: &mut Exposition) {
    for location in locations {
        out.set(
            &LOCATION_INFO,
            labels(&[("location_id", &location.id), ("name", &location.name)]),
            1.0,
        );
        if let Some(at) = location.last_successful_member_sync {
            out.set(
                &MEMBER_SYNC,
                labels(&[("location_id", &location.id)]),
                at as f64,
            );
        }
        if let Some(members) = location.synced_members {
            out.set(
                &SYNCED_MEMBERS,
                labels(&[("location_id", &location.id)]),
                members as f64,
            );
        }
    }
}

/// The kiosks that could be checking in: set up with a key and neither deleted,
/// retired nor replaced.
fn working_kiosks(sessions: Vec<Session>) -> Vec<Session> {
    sessions
        .into_iter()
        .filter(|s| s.is_live() && s.retired_at.is_none() && s.key_fingerprint.is_some())
        .collect()
}

/// The environment a kiosk last said it runs. It is the kiosk's own word, so only the
/// names we know become a label.
fn kiosk_env(kiosk: &Session) -> &'static str {
    let env = kiosk
        .client_info
        .as_ref()
        .and_then(|info| info.env.as_deref());
    match env {
        Some("prod") => "prod",
        Some("preprod") => "preprod",
        Some("qa") => "qa",
        Some("test") => "test",
        Some(_) => "other",
        None => "unknown",
    }
}

fn add_kiosks(kiosks: &[Session], out: &mut Exposition) {
    for kiosk in kiosks {
        let Some(last_contact) = kiosk.last_contact else {
            continue;
        };
        out.set(
            &KIOSK_LAST_CONTACT,
            labels(&[
                ("session_id", &kiosk.id),
                ("name", &kiosk.name),
                ("location_id", &kiosk.location_id),
                ("env", kiosk_env(kiosk)),
            ]),
            last_contact as f64,
        );
    }
}

fn signed_in_labels(location_id: &str, guest: bool, forgotten: bool) -> super::exposition::Labels {
    labels(&[
        ("location_id", location_id),
        ("kind", if guest { "guest" } else { "member" }),
        ("age", if forgotten { "over_12h" } else { "under_12h" }),
    ])
}

/// Units with a working kiosk are always present, at 0 when nobody is there. Others
/// appear only while someone is signed in.
fn add_signed_in(
    periods: &[Period],
    kiosk_units: &BTreeSet<String>,
    now: u64,
    out: &mut Exposition,
) {
    for location_id in kiosk_units {
        for (guest, forgotten) in [(false, false), (false, true), (true, false), (true, true)] {
            out.zero(&SIGNED_IN, signed_in_labels(location_id, guest, forgotten));
        }
    }
    for period in periods {
        let forgotten = now.saturating_sub(period.start_time) >= FORGOTTEN_AFTER_S;
        let guest = period.guest_name.is_some();
        out.add(
            &SIGNED_IN,
            signed_in_labels(&period.location_id, guest, forgotten),
            1.0,
        );
    }
}

fn add_queues(queues: &[QueueDepth], out: &mut Exposition) {
    for depth in queues {
        for (state, count) in [
            ("visible", depth.visible),
            ("in_flight", depth.in_flight),
            ("delayed", depth.delayed),
        ] {
            out.set(
                &QUEUE_MESSAGES,
                labels(&[("queue", &depth.queue), ("state", state)]),
                count as f64,
            );
        }
    }
}

/// Keep the rows that read, logging those that don't: the daily database check reports
/// them properly, and one bad row shouldn't hide everyone else.
fn readable<T>(rows: Vec<db::Result<T>>) -> impl Iterator<Item = T> {
    rows.into_iter().filter_map(|row| {
        row.inspect_err(|e| tracing::warn!("metrics: skipping an unreadable row: {e}"))
            .ok()
    })
}

async fn scan_sessions<D: db::Handler>(db: &D) -> Result<Vec<Session>> {
    let mut sessions = Vec::new();
    let mut cursor = None;
    loop {
        let page = db
            .scan_sessions(cursor, SCAN_PAGE)
            .await
            .context("scanning sessions")?;
        sessions.extend(readable(page.rows));
        cursor = page.next;
        if cursor.is_none() {
            return Ok(sessions);
        }
    }
}

async fn open_periods<D: db::Handler>(db: &D) -> Result<Vec<Period>> {
    let rows = db
        .list_open_periods()
        .await
        .context("listing open periods")?;
    Ok(readable(rows).collect())
}

/// Read the depth of each queue in [`QUEUE_URLS_VAR`].
pub async fn queue_depths() -> Result<Vec<QueueDepth>> {
    let urls = std::env::var(QUEUE_URLS_VAR).unwrap_or_default();
    let urls = Vec::from_iter(urls.split(',').map(str::trim).filter(|url| !url.is_empty()));
    if urls.is_empty() {
        return Ok(Vec::new());
    }
    let client = aws_sdk_sqs::Client::new(&crate::aws_config_loader().load().await);
    let mut depths = Vec::with_capacity(urls.len());
    for url in urls {
        depths.push(queue_depth(&client, url).await?);
    }
    Ok(depths)
}

async fn queue_depth(client: &aws_sdk_sqs::Client, url: &str) -> Result<QueueDepth> {
    let queue = url.rsplit('/').next().unwrap_or(url).to_owned();
    let response = client
        .get_queue_attributes()
        .queue_url(url)
        .attribute_names(QueueAttributeName::ApproximateNumberOfMessages)
        .attribute_names(QueueAttributeName::ApproximateNumberOfMessagesNotVisible)
        .attribute_names(QueueAttributeName::ApproximateNumberOfMessagesDelayed)
        .send()
        .await
        .with_context(|| format!("reading the depth of {queue}"))?;
    let count = |name: QueueAttributeName| -> Result<u64> {
        response
            .attributes()
            .and_then(|attributes| attributes.get(&name))
            .with_context(|| format!("{queue} did not report {name}"))?
            .parse()
            .with_context(|| format!("{queue} reported a bad {name}"))
    };
    Ok(QueueDepth {
        visible: count(QueueAttributeName::ApproximateNumberOfMessages)?,
        in_flight: count(QueueAttributeName::ApproximateNumberOfMessagesNotVisible)?,
        delayed: count(QueueAttributeName::ApproximateNumberOfMessagesDelayed)?,
        queue,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every database read fails, so what's left is what survives an outage.
    #[tokio::test]
    async fn a_part_that_cannot_be_read_does_not_fail_the_scrape() {
        let mut out = Exposition::default();
        let queues = vec![QueueDepth {
            queue: "seslogin-nitc-export-dlq".into(),
            visible: 3,
            in_flight: 0,
            delayed: 0,
        }];
        collect(&crate::mockdb::Handler, Ok(queues), 0, &mut out).await;
        let text = out.render();
        for (collector, ok) in [
            ("signed_in", 0),
            ("kiosks", 0),
            ("locations", 0),
            ("queues", 1),
        ] {
            let line = format!("seslogin_collector_success{{collector=\"{collector}\"}} {ok}\n");
            assert!(text.contains(&line), "{line} in {text}");
        }
        assert!(
            text.contains(
                "seslogin_queue_messages{queue=\"seslogin-nitc-export-dlq\",state=\"visible\"} 3\n"
            ),
            "{text}"
        );
        assert!(!text.contains("seslogin_signed_in{"), "{text}");
    }
}

//! SESLogin's Prometheus metrics: what `seslogin-metrics` serves at `/metrics`.
//!
//! Prometheus runs on a private network that accepts no inbound connections, so it
//! scrapes us: one authenticated HTTPS endpoint ([`http`]), a Lambda of its own with
//! read-only access. Everything on it is assembled per scrape and rendered by
//! [`exposition`]:
//!
//! - [`live`]: gauges read from the database and queues at that moment, such as how
//!   many people are signed in.
//! - [`stored`]: totals of what has happened, such as API requests. A Lambda's memory
//!   doesn't outlive it, so they are counted from log lines by [`ingest`]
//!   (`seslogin-metrics-ingest`), which CloudWatch Logs invokes with each batch, and kept
//!   in the `metric` table. No request ever waits on them. The lines are the API's own
//!   about each request, [`events`] for the rest, and SES's about each email.
//! - [`active`]: how many different members have used the system lately.
//!
//! Nothing here may identify a person: labels carry unit and kiosk ids and names, never
//! a member, user or email.

pub mod active;
pub mod events;
pub mod exposition;
pub mod http;
pub mod ingest;
pub mod live;
pub(crate) mod ses_events;
pub mod stored;

use crate::db;

/// Everything `/metrics` serves, as of now.
pub async fn scrape<D: db::Handler>(db: &D) -> String {
    let mut out = exposition::Exposition::default();
    let queues = live::queue_depths().await;
    let now = crate::clock::now_sec();
    let kiosk_units = live::collect(db, queues, now, &mut out).await;
    stored::collect(db, &kiosk_units, now, &mut out).await;
    out.render()
}

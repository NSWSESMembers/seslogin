//! SESLogin's Prometheus metrics: what `seslogin-metrics` serves at `/metrics`.
//!
//! Prometheus runs on a private network that accepts no inbound connections, so it
//! scrapes us: one authenticated HTTPS endpoint ([`http`]), a Lambda of its own with
//! read-only access. Everything on it is assembled per scrape and rendered by
//! [`exposition`]:
//!
//! - [`live`]: gauges read from the database and queues at that moment, such as how
//!   many people are signed in.
//!
//! Nothing here may identify a person: labels carry unit and kiosk ids and names, never
//! a member, user or email.

pub mod exposition;
pub mod http;
pub mod live;

use crate::db;

/// Everything `/metrics` serves, as of now.
pub async fn scrape<D: db::Handler>(db: &D) -> String {
    let mut out = exposition::Exposition::default();
    let queues = live::queue_depths().await;
    live::collect(db, queues, crate::clock::now_sec(), &mut out).await;
    out.render()
}

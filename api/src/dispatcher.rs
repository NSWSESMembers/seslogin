//! The member sync dispatcher: `seslogin-dispatcher`, fired hourly by EventBridge, and
//! the `dispatcher` CLI.
//!
//! Each location is hashed into one of 24 hour buckets
//! ([`queue::location_hour_bucket`]); every run enqueues a member sync for the enabled
//! locations with a headquarters id whose bucket is the current UTC hour, so each is
//! synced once a day at a consistent hour. `sync-members-lambda` consumes the queue.
//!
//! The CLI is a dry run unless `--apply`: it lists the locations it would enqueue, for
//! the current hour or `--hour`.

use anyhow::{Context, Result};
use chrono::Timelike as _;
use tracing::info;

use crate::db::{ListLocationsFilter, Location, LocationStore as _};
use crate::job::{Job, JobContext};
use crate::{dynamodb, queue, sqs};

/// Whether a location is due a member sync in `hour` (UTC, 0–23): it has a non-blank
/// headquarters id and its bucket is `hour`. Only enabled locations are considered.
pub fn is_due(location_id: &str, headquarters_id: Option<&str>, hour: u64) -> bool {
    headquarters_id.is_some_and(|hq_id| !hq_id.trim().is_empty())
        && queue::location_hour_bucket(location_id) == hour
}

pub struct DispatcherJob;

#[derive(clap::Args)]
pub struct DispatcherJobArgs {
    /// Dispatch for this UTC hour (0-23) instead of the current one. Dry run only.
    #[arg(long, value_parser = clap::value_parser!(u64).range(0..24), conflicts_with = "apply")]
    pub hour: Option<u64>,
}

impl Job for DispatcherJob {
    const NAME: &'static str = "dispatcher";
    const ABOUT: &'static str = "Enqueue the member syncs due this hour";
    const APPLY_HELP: &'static str = "Enqueue the syncs. Without it this is a dry run, which \
        lists the locations it would enqueue";
    type Args = DispatcherJobArgs;
    type Output = usize;

    fn lambda_args(_event: &serde_json::Value) -> Result<DispatcherJobArgs> {
        Ok(DispatcherJobArgs { hour: None })
    }

    fn lambda_response(sent: &usize) -> serde_json::Value {
        serde_json::json!({ "sent": sent })
    }

    async fn run(ctx: &JobContext, args: DispatcherJobArgs) -> Result<usize> {
        let hour = args
            .hour
            .unwrap_or_else(|| u64::from(chrono::Utc::now().hour()));
        // Read-only even when applying: the dispatcher only lists locations.
        let db = dynamodb::Handler::new(ctx.db_prefix()?, true).await;
        let locations = db.list_locations(ListLocationsFilter::EnabledOnly).await?;
        let due: Vec<&Location> = locations
            .iter()
            .filter(|l| is_due(&l.id, l.ses_api_headquarters_id.as_deref(), hour))
            .collect();

        if ctx.mode.is_dry_run() {
            for location in &due {
                info!(
                    "would enqueue member sync for {} ({})",
                    location.id, location.name
                );
            }
            info!("hour={hour} would_send={}", due.len());
            return Ok(0);
        }

        let queue_url =
            std::env::var("MEMBER_SYNC_QUEUE_URL").context("MEMBER_SYNC_QUEUE_URL must be set")?;
        let aws_cfg = aws_config::load_defaults(aws_config::BehaviorVersion::latest()).await;
        let sqs_client = aws_sdk_sqs::Client::new(&aws_cfg);
        let mut sent = 0usize;
        for location in due {
            sqs::enqueue_location_sync(&sqs_client, &queue_url, &location.id).await?;
            sent += 1;
        }
        info!("hour={hour} sent={sent}");
        Ok(sent)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn due_needs_a_headquarters_id_and_this_hours_bucket() {
        let hour = queue::location_hour_bucket("loc0");
        assert!(is_due("loc0", Some("HQ"), hour));
        assert!(!is_due("loc0", Some("HQ"), (hour + 1) % 24));
        assert!(!is_due("loc0", None, hour));
        assert!(!is_due("loc0", Some("  "), hour));
    }
}

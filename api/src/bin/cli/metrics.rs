//! `cli metrics`: the `metric` table behind Prometheus.

use anyhow::Result;
use clap::Subcommand;
use seslogin::dynamodb;

use super::format::now_secs;

#[derive(Subcommand, Debug)]
pub(super) enum MetricsCmd {
    /// Fill in when each member was last active from the last 30 days of periods, so that
    /// `seslogin_active_members` is right from the start. Run it once, after setting up
    /// metrics. WRITES to the `metric` table — pass the global `--dry-run` to only count
    /// the members.
    BackfillActivity,
}

pub(super) async fn run_metrics_backfill_activity(db_prefix: &str, dry_run: bool) -> Result<()> {
    let db = dynamodb::Handler::new(db_prefix, dry_run).await;
    let members = seslogin::metrics::active::backfill(&db, now_secs(), dry_run).await?;
    let done = if dry_run {
        "would be recorded"
    } else {
        "recorded"
    };
    println!("{members} member(s) {done}");
    Ok(())
}

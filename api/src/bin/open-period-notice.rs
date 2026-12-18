use anyhow::{Result, bail};
use clap::Parser;
use seslogin::open_period_notice::NoticeScope;
use seslogin::request_metrics::{self, RequestMetrics};
use seslogin::{clock, dynamodb, open_period_notice, sesmail};
use std::sync::Arc;
use std::time::Instant;

/// Run the open-period ("you forgot to sign out") notice job manually.
///
/// Covers the locations with sign-out reminders turned on. Defaults to a dry run:
/// nothing is sent and no marker is written, so it is safe to point at any environment
/// to see what *would* happen.
#[derive(Parser)]
struct Cli {
    /// Send the emails. Without it this is a dry run, which prints the email
    /// content to stdout instead of sending it, and records nothing.
    #[arg(long)]
    apply: bool,

    /// Only consider this member's entries (person ID).
    #[arg(long)]
    person_id: Option<String>,

    /// Preview this location whether or not it has sign-out reminders turned on.
    /// Repeatable. Dry run only.
    #[arg(long = "location-id", conflicts_with = "apply")]
    location_ids: Vec<String>,

    /// Preview every enabled location: how many emails would turning it on everywhere
    /// send? Dry run only.
    #[arg(long, conflicts_with_all = ["apply", "location_ids"])]
    all_locations: bool,

    /// Evaluate as though it were this Unix timestamp, e.g. to preview a later wave or
    /// to run at night. Dry run only: the send markers must carry real times.
    #[arg(long, conflicts_with = "apply")]
    now: Option<u64>,

    /// Send every email to this address instead of the member's.
    #[arg(long)]
    override_to: Option<String>,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Cli::parse();
    seslogin::load_cli_env();
    tracing_subscriber::fmt::init();

    let dry_run = !args.apply;
    let mut notice =
        open_period_notice::NoticeArgs::from_env(args.now.unwrap_or_else(clock::now_sec), dry_run);
    notice.person_id_filter = args.person_id;
    notice.override_to = args.override_to;
    if args.all_locations {
        notice.scope = NoticeScope::PreviewAll;
    } else if !args.location_ids.is_empty() {
        notice.scope = NoticeScope::Preview(args.location_ids);
    }

    let db_prefix = std::env::var("DB_PREFIX")?;
    let db = dynamodb::Handler::new(&db_prefix, dry_run).await;
    let mailer = sesmail::Mailer::new().await;

    let started = Instant::now();
    let metrics = Arc::new(RequestMetrics::default());
    let stats = request_metrics::METRICS
        .scope(
            metrics.clone(),
            open_period_notice::run(&db, &mailer, &notice),
        )
        .await?;
    open_period_notice::log_stats(&stats, started.elapsed().as_millis());
    tracing::info!(
        "mode={} rru={:.1} wru={:.1}",
        if dry_run { "dry-run" } else { "apply" },
        metrics.read_units(),
        metrics.write_units(),
    );
    if stats.failures() > 0 {
        bail!("{} failure(s), see the log above", stats.failures());
    }
    Ok(())
}

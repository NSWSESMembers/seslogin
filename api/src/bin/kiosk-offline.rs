use anyhow::{Result, bail};
use clap::Parser;
use seslogin::request_metrics::{self, RequestMetrics};
use seslogin::{clock, dynamodb, kiosk_offline, sesmail};
use std::sync::Arc;
use std::time::Instant;

/// Run the kiosk offline alert job manually.
///
/// Defaults to a dry run: nothing is sent and nothing is recorded, so it is safe to
/// point at any environment to see what *would* happen. The SNS alert for every kiosk
/// going quiet at once is only ever sent by the Lambda; here it is reported.
#[derive(Parser)]
struct Cli {
    /// Send the emails and record them. Without it this is a dry run, which prints the
    /// emails to stdout instead.
    #[arg(long)]
    apply: bool,

    /// Only consider this kiosk (session ID).
    #[arg(long)]
    session_id: Option<String>,

    /// Evaluate as though it were this Unix timestamp. Dry run only: what is recorded
    /// must carry real times.
    #[arg(long, conflicts_with = "apply")]
    now: Option<u64>,

    /// Send every email to this address instead of the recipient's.
    #[arg(long)]
    override_to: Option<String>,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Cli::parse();
    seslogin::load_cli_env();
    tracing_subscriber::fmt::init();

    let dry_run = !args.apply;
    let job = kiosk_offline::JobArgs {
        now: args.now.unwrap_or_else(clock::now_sec),
        dry_run,
        session_id_filter: args.session_id,
        override_to: args.override_to,
    };

    let db_prefix = std::env::var("DB_PREFIX")?;
    let db = dynamodb::Handler::new(&db_prefix, dry_run).await;
    let mailer = sesmail::Mailer::new().await;

    let started = Instant::now();
    let metrics = Arc::new(RequestMetrics::default());
    let stats = request_metrics::METRICS
        .scope(metrics.clone(), kiosk_offline::run(&db, &mailer, &job))
        .await?;
    kiosk_offline::log_stats(&stats, started.elapsed().as_millis());
    if let Some(quiet) = &stats.global_quiet {
        println!(
            "--- No kiosk anywhere has checked in recently; the Lambda would {}alert SNS: ---\n{}",
            if quiet.already_alerted { "not " } else { "" },
            kiosk_offline::global_alert_message(quiet, job.now),
        );
    }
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

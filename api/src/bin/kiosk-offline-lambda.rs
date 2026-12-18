use anyhow::anyhow;
use lambda_runtime::{Error as LambdaError, LambdaEvent, run, service_fn, tracing};
use serde_json::{Value, json};
use seslogin::request_metrics::{self, RequestMetrics};
use seslogin::{clock, dynamodb, kiosk_offline, sesmail};
use std::sync::Arc;
use std::time::Instant;

/// Emails the people a unit's Admins chose when one of its kiosks goes offline, and
/// when it is back.
///
/// Scheduled every 5 minutes. All the logic lives in `kiosk_offline` so the CLI twin
/// can run the exact same code as a dry run.
async fn handler(_event: LambdaEvent<Value>) -> Result<Value, LambdaError> {
    let db_prefix = std::env::var("DB_PREFIX").map_err(|_| anyhow!("DB_PREFIX must be set"))?;
    // Writable: the one-alert-per-outage record is a write to the session row.
    let db = dynamodb::Handler::new(&db_prefix, false).await;
    let mailer = sesmail::Mailer::new().await;
    let now = clock::now_sec();
    let args = kiosk_offline::JobArgs {
        now,
        dry_run: false,
        session_id_filter: None,
        override_to: None,
    };

    let started = Instant::now();
    let metrics = Arc::new(RequestMetrics::default());
    let result = request_metrics::METRICS
        .scope(metrics.clone(), kiosk_offline::run(&db, &mailer, &args))
        .await;
    tracing::info!(
        "rru={:.1} wru={:.1}",
        metrics.read_units(),
        metrics.write_units(),
    );

    let stats = result?;
    kiosk_offline::log_stats(&stats, started.elapsed().as_millis());

    // Every kiosk quiet at once is almost certainly our outage, so it pages us once
    // instead of emailing every unit. Alerting lives here rather than in the shared
    // module so a CLI dry run can never page anyone.
    if let Some(quiet) = &stats.global_quiet
        && !quiet.already_alerted
    {
        alert_global_quiet(quiet, now).await?;
        kiosk_offline::record_global_alert(&db, quiet, now).await?;
    }

    // Fail the invocation so the alarm on this Lambda's errors fires. A retry is safe:
    // every alert that went out is recorded, and one nobody received was forgotten so
    // it is tried again.
    if stats.failures() > 0 {
        return Err(anyhow!(
            "{} unreadable kiosk(s), {} email(s) not sent, {} other failure(s)",
            stats.unreadable,
            stats.send_failures,
            stats.other_failures,
        )
        .into());
    }

    Ok(json!({
        "ok": stats.global_quiet.is_none(),
        "sentOffline": stats.sent_offline,
        "sentBackOnline": stats.sent_back_online,
        "globalQuiet": stats.global_quiet.is_some(),
    }))
}

async fn alert_global_quiet(
    quiet: &kiosk_offline::GlobalQuiet,
    now: u64,
) -> Result<(), LambdaError> {
    let topic_arn =
        std::env::var("SNS_TOPIC_ARN").map_err(|_| anyhow!("SNS_TOPIC_ARN must be set"))?;
    let aws_cfg = aws_config::load_defaults(aws_config::BehaviorVersion::latest()).await;
    aws_sdk_sns::Client::new(&aws_cfg)
        .publish()
        .topic_arn(&topic_arn)
        .subject("SESLogin: no kiosk has checked in")
        .message(kiosk_offline::global_alert_message(quiet, now))
        .send()
        .await
        .map_err(|e| anyhow!("Failed to publish SNS alert: {e}"))?;
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), LambdaError> {
    tracing::init_default_subscriber();
    run(service_fn(handler)).await
}

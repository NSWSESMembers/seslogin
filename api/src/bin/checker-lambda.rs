use anyhow::{Result, anyhow};
use aws_sdk_sns::Client as SnsClient;
use lambda_runtime::{Error as LambdaError, LambdaEvent, run, service_fn, tracing};
use serde_json::{Value, json};
use seslogin::audit::{self, AuditContext, AuditingHandler};
use seslogin::db::Handler;
use seslogin::db_check::{self, Severity};
use seslogin::dynamodb;
use seslogin::kiosk_key_reconcile;
use seslogin::request_metrics::{self, RequestMetrics};
use seslogin::session_retire;
use std::sync::Arc;

const STALE_THRESHOLD_SECS: u64 = 30 * 3600;

/// The daily housekeeping run: retire dead kiosk sessions, check the `kiosk_key` table
/// agrees with the session rows, alert on locations whose member sync has gone stale,
/// then check the whole database is consistent. They are independent — a failed
/// retirement must not suppress the sync alert — so all of them always run, and the
/// invocation fails afterwards if one did.
async fn handler(_event: LambdaEvent<Value>) -> Result<Value, LambdaError> {
    let metrics = Arc::new(RequestMetrics::default());
    let result = request_metrics::METRICS
        .scope(metrics.clone(), async move {
            let sns_topic_arn =
                std::env::var("SNS_TOPIC_ARN").map_err(|_| anyhow!("SNS_TOPIC_ARN must be set"))?;

            let db_prefix =
                std::env::var("DB_PREFIX").map_err(|_| anyhow!("DB_PREFIX must be set"))?;
            let db = AuditingHandler::new(dynamodb::Handler::new(&db_prefix, false).await);

            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("time went backwards")
                .as_secs();

            let retired = audit::scope(
                AuditContext::system("session-retire"),
                session_retire::run(&db, now, session_retire::GRACE_S, false),
            )
            .await
            .map_err(anyhow::Error::from)
            .and_then(|summary| {
                if summary.has_errors() {
                    Err(anyhow!(
                        "session retirement: {} failed, {} unreadable",
                        summary.failed,
                        summary.unreadable
                    ))
                } else {
                    Ok(summary.retired)
                }
            });
            if let Err(e) = &retired {
                tracing::error!("Session retirement failed: {e}");
            }

            // After retirement, which unbinds keys, so the two don't race.
            let kiosk_key_drift = check_kiosk_keys(&db, &sns_topic_arn, now).await;
            if let Err(e) = &kiosk_key_drift {
                tracing::error!("kiosk_key check failed: {e}");
            }

            let member_sync = check_member_sync(&db, &sns_topic_arn, now).await;
            if let Err(e) = &member_sync {
                tracing::error!("member sync check failed: {e}");
            }

            // Last, because it is by far the slowest: if it ever runs into the Lambda
            // timeout, everything else has been done.
            let db_findings = check_database(&db, &sns_topic_arn).await;
            if let Err(e) = &db_findings {
                tracing::error!("database check failed: {e:#}");
            }

            let mut out = member_sync?;
            out["sessions_retired"] = json!(retired?);
            out["kiosk_key_drift"] = json!(kiosk_key_drift?);
            out["db_check_findings"] = json!(db_findings?);
            Ok::<_, anyhow::Error>(out)
        })
        .await;
    tracing::info!(
        "rru={:.1} wru={:.1}",
        metrics.read_units(),
        metrics.write_units(),
    );
    result.map_err(LambdaError::from)
}

/// Compare `kiosk_key` with the session rows, report-only, and alert via SNS on any
/// disagreement (plans/kiosk-key-binding.md, step 2.3). Returns how many key rows
/// disagree. Fails only if a table can't be scanned or the alert can't be sent.
///
/// Doesn't repair: a disagreement means some writer missed its `kiosk_key` write, and
/// the phase 3 switch must wait until a person has found out which. Repair it with
/// `cli kiosk-key reconcile` once understood.
async fn check_kiosk_keys(db: &impl Handler, sns_topic_arn: &str, now: u64) -> Result<usize> {
    let summary = kiosk_key_reconcile::run(db, now, true).await?;
    let drift = summary.plan.bind.len()
        + summary.plan.unbind.len()
        + summary.plan.duplicates.len()
        + summary.plan.keyless.len();
    let Some(report) = summary.report() else {
        tracing::info!(
            "kiosk_key agrees with {} session row(s)",
            summary.sessions_scanned
        );
        return Ok(0);
    };
    let message = format!(
        "{report}\nA kiosk set up or removed during the check can show here once: run \
         `cli --dry-run kiosk-key reconcile` against seslogin_prod to see whether it \
         persists. If it does, a writer is missing its kiosk_key write \
         (plans/kiosk-key-binding.md). `cli kiosk-key reconcile` repairs it."
    );
    tracing::warn!("{message}");
    publish_alert(sns_topic_arn, "SESLogin: kiosk_key drift", &message).await?;
    Ok(drift)
}

/// Run `db-check` with its default settings, report-only, and alert via SNS on any
/// finding that is a warning or worse. Returns how many there were. Fails only if the
/// check couldn't run or the alert can't be sent.
async fn check_database(db: &impl Handler, sns_topic_arn: &str) -> Result<usize> {
    let config = db_check::Config {
        // SNS refuses a message over 256 KB, and the counts show when there are more.
        max_findings_per_kind: 10,
        ..db_check::Config::default()
    };
    let report = db_check::run(db, config).await?;
    let findings = report.count_at_or_above(Severity::Warning);
    if findings == 0 {
        tracing::info!("database check found nothing wrong: {:?}", report.stats);
        return Ok(0);
    }
    let message = format!(
        "{}\nRun `cargo run --bin db-check -- --db-prefix seslogin_prod` for the full \
         report; it only reads.",
        report.render_text(Severity::Warning)
    );
    tracing::warn!("{message}");
    publish_alert(sns_topic_arn, "SESLogin: database check findings", &message).await?;
    Ok(findings)
}

async fn publish_alert(sns_topic_arn: &str, subject: &str, message: &str) -> Result<()> {
    let aws_cfg = aws_config::load_defaults(aws_config::BehaviorVersion::latest()).await;
    SnsClient::new(&aws_cfg)
        .publish()
        .topic_arn(sns_topic_arn)
        .subject(subject)
        .message(message)
        .send()
        .await
        .map_err(|e| anyhow!("Failed to publish SNS alert: {e}"))?;
    Ok(())
}

/// Alert, via SNS, on every syncable location without a successful member sync in the
/// past [`STALE_THRESHOLD_SECS`].
async fn check_member_sync(db: &impl Handler, sns_topic_arn: &str, now: u64) -> Result<Value> {
    let locations = db
        .list_locations(seslogin::db::ListLocationsFilter::EnabledOnly)
        .await?;
    let stale_cutoff = now.saturating_sub(STALE_THRESHOLD_SECS);

    let stale: Vec<_> = locations
        .iter()
        .filter(|loc| {
            loc.ses_api_headquarters_id
                .as_deref()
                .map(|id| !id.trim().is_empty())
                .unwrap_or(false)
        })
        .filter(|loc| {
            loc.last_successful_member_sync
                .map(|t| t < stale_cutoff)
                .unwrap_or(true)
        })
        .collect();

    if stale.is_empty() {
        tracing::info!(
            "All {} syncable location(s) are up to date",
            locations.len()
        );
        return Ok(json!({ "ok": true, "stale_locations": 0 }));
    }

    let lines: Vec<String> = stale
        .iter()
        .map(|loc| match loc.last_successful_member_sync {
            None => format!("  - {} ({}): never synced", loc.name, loc.id),
            Some(t) => {
                let hours_ago = (now - t) / 3600;
                format!(
                    "  - {} ({}): last synced {}h ago",
                    loc.name, loc.id, hours_ago
                )
            }
        })
        .collect();

    let message = format!(
        "{} location(s) have not had a successful member sync in the past 30 hours:\n\n{}\n\nCheck CloudWatch logs for seslogin-sync-members and seslogin-dispatcher.",
        stale.len(),
        lines.join("\n"),
    );

    tracing::warn!("{}", message);

    publish_alert(sns_topic_arn, "SESLogin: member sync stale alert", &message).await?;

    Ok(json!({
        "ok": false,
        "stale_locations": stale.len(),
        "alert_sent": true,
    }))
}

#[tokio::main]
async fn main() -> Result<(), LambdaError> {
    tracing::init_default_subscriber();
    run(service_fn(handler)).await
}

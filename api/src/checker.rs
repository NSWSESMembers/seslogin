//! The daily housekeeping run, as a [`Job`]: `seslogin-checker` (06:00 Sydney) and the
//! `checker` CLI.
//!
//! Retire dead kiosk sessions, close sign-ins left open for 30 days, check the `kiosk_key` table agrees with the session
//! rows, alert on locations whose member sync has gone stale, then check the whole
//! database is consistent. They are independent — a failed retirement must not
//! suppress the sync alert — so all of them always run, and the run fails afterwards
//! if one did.
//!
//! Only the Lambda pages SNS. The CLI prints each alert it would have sent instead,
//! and is a dry run unless `--apply`, which then retires sessions and closes periods too.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

use crate::audit::{self, AuditContext, AuditingHandler};
use crate::db::Handler;
use crate::db_check::{self, Severity};
use crate::job::{Job, JobContext, Runner};
use crate::{clock, dynamodb, kiosk_key_reconcile, period_auto_close, session_retire};

const STALE_THRESHOLD_SECS: u64 = 30 * 3600;

/// Where an alert goes: SNS from the Lambda, stdout from the CLI.
pub enum Alerts {
    Sns { topic_arn: String },
    Print,
}

impl Alerts {
    fn for_runner(runner: Runner) -> Result<Self> {
        Ok(match runner {
            Runner::Lambda => Alerts::Sns {
                topic_arn: std::env::var("SNS_TOPIC_ARN")
                    .map_err(|_| anyhow!("SNS_TOPIC_ARN must be set"))?,
            },
            Runner::Cli => Alerts::Print,
        })
    }

    /// Whether [`Alerts::send`] really sends.
    fn sends(&self) -> bool {
        matches!(self, Alerts::Sns { .. })
    }

    async fn send(&self, subject: &str, message: &str) -> Result<()> {
        match self {
            Alerts::Sns { topic_arn } => crate::job::publish_sns(topic_arn, subject, message).await,
            Alerts::Print => {
                println!("--- The Lambda would alert SNS: {subject} ---\n{message}");
                Ok(())
            }
        }
    }
}

pub struct CheckerJob;

#[derive(clap::Args)]
pub struct CheckerJobArgs {}

impl Job for CheckerJob {
    const NAME: &'static str = "checker";
    const ABOUT: &'static str = "Run the daily housekeeping checks manually";
    const APPLY_HELP: &'static str = "Retire dead kiosk sessions, and close sign-ins left open for \
        30 days. Without it this is a dry run, which reports what it would change. The checks only read either way, \
        and SNS is never paged from here: each alert is printed instead";
    type Args = CheckerJobArgs;
    type Output = Value;

    fn lambda_args(_event: &Value) -> Result<CheckerJobArgs> {
        Ok(CheckerJobArgs {})
    }

    fn lambda_response(output: &Value) -> Value {
        output.clone()
    }

    async fn run(ctx: &JobContext, _args: CheckerJobArgs) -> Result<Value> {
        let alerts = Alerts::for_runner(ctx.runner)?;
        let dry_run = ctx.mode.is_dry_run();
        let db = AuditingHandler::new(dynamodb::Handler::new(ctx.db_prefix()?, dry_run).await);
        let now = clock::now_sec();

        let retired = audit::scope(
            AuditContext::system("session-retire"),
            session_retire::run(&db, now, session_retire::GRACE_S, dry_run),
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

        let auto_closed = audit::scope(
            AuditContext::system("period-auto-close"),
            auto_close_periods(&db, &alerts, now, dry_run),
        )
        .await;
        if let Err(e) = &auto_closed {
            tracing::error!("Period auto-close failed: {e:#}");
        }

        // After retirement, which unbinds keys, so the two don't race.
        let kiosk_key_drift = check_kiosk_keys(&db, &alerts, now).await;
        if let Err(e) = &kiosk_key_drift {
            tracing::error!("kiosk_key check failed: {e}");
        }

        let member_sync = check_member_sync(&db, &alerts, now).await;
        if let Err(e) = &member_sync {
            tracing::error!("member sync check failed: {e}");
        }

        // Last, because it is by far the slowest: if it ever runs into the Lambda
        // timeout, everything else has been done.
        let db_findings = check_database(&db, &alerts).await;
        if let Err(e) = &db_findings {
            tracing::error!("database check failed: {e:#}");
        }

        let mut out = member_sync?;
        out["sessions_retired"] = json!(retired?);
        out["periods_auto_closed"] = json!(auto_closed?);
        out["kiosk_key_drift"] = json!(kiosk_key_drift?);
        out["db_check_findings"] = json!(db_findings?);
        if ctx.runner == Runner::Cli {
            println!("{out}");
        }
        Ok(out)
    }
}

/// Close the sign-ins nobody signed out of, returning how many were. Alerts via SNS, and
/// closes none, if there are suspiciously many.
async fn auto_close_periods(
    db: &impl Handler,
    alerts: &Alerts,
    now: u64,
    dry_run: bool,
) -> Result<usize> {
    let summary = period_auto_close::run(db, now, dry_run).await?;
    if summary.refused {
        let message = format!(
            "{} sign-ins have been open for 30 days, over the limit of {} to close in one \
             run, so none were closed. Check that sign-outs are being saved. If they are \
             all genuinely forgotten, raise MAX_PER_RUN in api/src/period_auto_close.rs.",
            summary.due.len(),
            period_auto_close::MAX_PER_RUN,
        );
        alerts
            .send("SESLogin: too many sign-ins to close", &message)
            .await?;
    }
    if summary.failed > 0 || summary.unreadable > 0 {
        return Err(anyhow!(
            "{} failed, {} unreadable",
            summary.failed,
            summary.unreadable
        ));
    }
    Ok(summary.closed)
}

/// Compare `kiosk_key` with the session rows, report-only, and alert via SNS on any
/// disagreement. Returns how many key rows disagree. Fails only if a table can't be scanned or the alert can't be sent.
///
/// Doesn't repair: a disagreement means some writer missed its `kiosk_key` write, and
/// a person should find out which first. Repair it with `cli kiosk-key reconcile` once
/// understood.
async fn check_kiosk_keys(db: &impl Handler, alerts: &Alerts, now: u64) -> Result<usize> {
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
         (SCHEMA.md's kiosk_key). `cli kiosk-key reconcile` repairs it."
    );
    tracing::warn!("{message}");
    alerts.send("SESLogin: kiosk_key drift", &message).await?;
    Ok(drift)
}

/// Run `db-check` with its default settings, report-only, and alert via SNS on any
/// finding that is a warning or worse. Returns how many there were. Fails only if the
/// check couldn't run or the alert can't be sent.
async fn check_database(db: &impl Handler, alerts: &Alerts) -> Result<usize> {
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
    alerts
        .send("SESLogin: database check findings", &message)
        .await?;
    Ok(findings)
}

/// Alert, via SNS, on every syncable location without a successful member sync in the
/// past [`STALE_THRESHOLD_SECS`].
async fn check_member_sync(db: &impl Handler, alerts: &Alerts, now: u64) -> Result<Value> {
    let locations = db
        .list_locations(crate::db::ListLocationsFilter::EnabledOnly)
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

    alerts
        .send("SESLogin: member sync stale alert", &message)
        .await?;

    Ok(json!({
        "ok": false,
        "stale_locations": stale.len(),
        "alert_sent": alerts.sends(),
    }))
}

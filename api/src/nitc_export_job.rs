//! NITC export, as a [`Job`]: `seslogin-nitc-export`, which consumes one export per
//! SQS message, and the `nitc-export` CLI, whose subcommands run either phase by hand.
//!
//! A queued `period_export` message is Phase 1 for one period (`assign-period`); an
//! `event_export` message is Phase 2 for one event at the version it was queued with
//! (`sync-event --version`). Every flag falls back to its environment variable.

use anyhow::{Context, Result, anyhow, bail};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::job::{Job, JobContext, Runner};
use crate::metrics::events::{self, Event, NitcOutcome, NitcStage};
use crate::nitc_export::{self, EventSyncOutcome, NitcConfig, PeriodAssignOutcome};
use crate::{request_metrics, sqs};

pub struct NitcExportJob;

#[derive(clap::Args)]
pub struct NitcExportJobArgs {
    #[command(subcommand)]
    pub command: NitcCommand,

    /// Re-sync periods/events even if they are already synced.
    #[arg(long, global = true)]
    pub force: bool,

    /// Perform DB writes but do not enqueue SQS messages. Lets Phase 1 update the DB
    /// without triggering a queued Phase 2, so you can run Phase 2 locally afterwards.
    #[arg(long, global = true)]
    pub skip_queue: bool,

    #[arg(long, global = true)]
    pub ses_api_base_url: Option<String>,

    #[arg(long, global = true)]
    pub ses_api_key: Option<String>,

    #[arg(long, global = true)]
    pub db_prefix: Option<String>,

    #[arg(long, global = true)]
    pub nitc_queue_url: Option<String>,

    #[arg(long, global = true)]
    pub max_retries: Option<usize>,
}

#[derive(clap::Subcommand)]
pub enum NitcCommand {
    /// Assign a single period to its NITC event (Phase 1 only).
    AssignPeriod {
        /// The period ID to assign.
        period_id: String,
    },

    /// Assign every period belonging to a NITC event (Phase 1 only). Looks up all
    /// periods currently attached to the event and runs assign_period on each locally.
    AssignEventPeriods {
        /// The NITC event ID whose periods to (re-)assign.
        event_id: String,
    },

    /// Run Phase 2 sync on a single NITC event.
    SyncEvent {
        /// The NITC event ID to sync.
        event_id: String,

        /// Sync only if the event is still at this version, as a queued message does.
        /// Without it, the event is synced at its current version.
        #[arg(long)]
        version: Option<u64>,
    },

    /// Bump a period's version and enqueue a Phase 1 SQS message.
    BumpPeriod {
        /// The period ID to bump.
        period_id: String,
    },

    /// Bump a NITC event's version and enqueue a Phase 2 SQS message.
    BumpEvent {
        /// The NITC event ID to bump.
        event_id: String,
    },

    /// Scan all NITC-enabled locations for unsynced periods and enqueue them for export.
    Backfill {
        /// Only process this location ID.
        #[arg(long)]
        location_id: Option<String>,
    },
}

#[derive(Deserialize)]
struct SqsEvent {
    #[serde(rename = "Records")]
    records: Vec<SqsRecord>,
}

#[derive(Deserialize)]
struct SqsRecord {
    body: String,
}

/// A queued export, as `sqs::enqueue_period_nitc_export` and
/// `sqs::enqueue_nitc_event_export` write it.
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum NitcMessage {
    PeriodExport { period_id: String },
    EventExport { nitc_event_id: String, version: u64 },
}

/// The command one SQS event asks for. The queue's batch size is 1, so any other
/// number of records is refused rather than half-handled.
pub fn command_from_sqs_event(event: &Value) -> Result<NitcCommand> {
    let event = SqsEvent::deserialize(event).context("Failed to parse SQS event")?;
    let [record] = event.records.as_slice() else {
        bail!("Expected exactly 1 SQS record, got {}", event.records.len());
    };
    let message: NitcMessage =
        serde_json::from_str(&record.body).context("Failed to parse SQS message body")?;
    Ok(match message {
        NitcMessage::PeriodExport { period_id } => NitcCommand::AssignPeriod { period_id },
        NitcMessage::EventExport {
            nitc_event_id,
            version,
        } => NitcCommand::SyncEvent {
            event_id: nitc_event_id,
            version: Some(version),
        },
    })
}

fn nitc_config(ctx: &JobContext, args: &NitcExportJobArgs) -> Result<(NitcConfig, String)> {
    let required = |flag: &Option<String>, key: &str| {
        flag.clone()
            .or_else(|| std::env::var(key).ok())
            .ok_or_else(|| anyhow!("{key} is required"))
    };
    let db_prefix = required(
        &args.db_prefix.clone().or_else(|| ctx.db_prefix.clone()),
        "DB_PREFIX",
    )?;
    Ok((
        NitcConfig {
            dry_run: ctx.mode.is_dry_run(),
            force: args.force,
            skip_queue: args.skip_queue,
            ses_api_base_url: required(&args.ses_api_base_url, "SES_API_BASE_URL")?,
            ses_api_key: required(&args.ses_api_key, "SES_API_KEY")?,
            nitc_queue_url: required(&args.nitc_queue_url, "NITC_EXPORT_QUEUE_URL")?,
            max_retries: args
                .max_retries
                .or_else(|| {
                    std::env::var("NITC_MAX_RETRIES")
                        .ok()
                        .and_then(|v| v.parse().ok())
                })
                .unwrap_or(3),
        },
        db_prefix,
    ))
}

impl Job for NitcExportJob {
    const NAME: &'static str = "nitc-export";
    const ABOUT: &'static str =
        "Sync attendance periods to NITC (Non-Incident Training/Activity) events";
    const APPLY_HELP: &'static str = "Make the changes. Without it this is a dry run, which \
        prints what would happen without writing to the DB, calling SES, or enqueuing SQS \
        messages";
    type Args = NitcExportJobArgs;
    /// The Lambda's response, for the two commands a message can ask for.
    type Output = Value;

    fn lambda_args(event: &Value) -> Result<NitcExportJobArgs> {
        Ok(NitcExportJobArgs {
            command: command_from_sqs_event(event)?,
            force: false,
            skip_queue: false,
            ses_api_base_url: None,
            ses_api_key: None,
            db_prefix: None,
            nitc_queue_url: None,
            max_retries: None,
        })
    }

    fn lambda_response(output: &Value) -> Value {
        output.clone()
    }

    async fn run(ctx: &JobContext, args: NitcExportJobArgs) -> Result<Value> {
        // bump-period / bump-event exist purely to bump a version and enqueue the
        // follow-up SQS message, so --skip-queue would leave them with nothing to do.
        // Reject it rather than silently ignoring the flag.
        if args.skip_queue
            && matches!(
                args.command,
                NitcCommand::BumpPeriod { .. } | NitcCommand::BumpEvent { .. }
            )
        {
            bail!(
                "--skip-queue is not supported for bump-period/bump-event: their only purpose is to enqueue an SQS message"
            );
        }
        let (config, db_prefix) = nitc_config(ctx, &args)?;
        let clients = nitc_export::make_dynamodb_clients(&config, db_prefix).await?;

        match ctx.runner {
            Runner::Lambda => {
                let (msg_type, msg_id) = match &args.command {
                    NitcCommand::AssignPeriod { period_id } => ("period_export", period_id),
                    NitcCommand::SyncEvent { event_id, .. } => ("event_export", event_id),
                    _ => bail!("not a command a queued message can ask for"),
                };
                let msg_id = msg_id.clone();
                let result = run_message(args.command, &config, &clients).await;
                log_sqs_message(msg_type, &msg_id, &result);
                result
            }
            Runner::Cli => {
                run_cli(args.command, &config, &clients).await?;
                Ok(json!({ "ok": true }))
            }
        }
    }
}

/// Count one export towards the metrics.
fn note_export<T>(stage: NitcStage, result: &Result<T>, outcome: impl Fn(&T) -> NitcOutcome) {
    events::emit(Event::NitcExport {
        stage,
        outcome: result.as_ref().map_or(NitcOutcome::Failed, outcome),
    });
}

/// One queued export, answered with the JSON the Lambda returns.
async fn run_message<D: crate::db::Handler>(
    command: NitcCommand,
    config: &NitcConfig,
    clients: &nitc_export::NitcClients<D>,
) -> Result<Value> {
    match command {
        NitcCommand::AssignPeriod { period_id } => {
            let outcome = nitc_export::assign_period(&period_id, config, clients).await;
            note_export(NitcStage::Period, &outcome, |outcome| match outcome {
                PeriodAssignOutcome::Assigned(_) => NitcOutcome::Assigned,
                PeriodAssignOutcome::Detached(_) => NitcOutcome::Detached,
                PeriodAssignOutcome::Skipped(_) => NitcOutcome::Skipped,
                PeriodAssignOutcome::AlreadySynced => NitcOutcome::AlreadySynced,
            });
            let outcome = outcome?;
            Ok(json!({
                "ok": true,
                "type": "period_export",
                "period_id": period_id,
                "outcome": format!("{:?}", outcome),
            }))
        }
        NitcCommand::SyncEvent { event_id, version } => {
            let outcome = nitc_export::sync_nitc_event(&event_id, version, config, clients).await;
            note_export(NitcStage::Event, &outcome, |outcome| match outcome {
                EventSyncOutcome::Synced(_) => NitcOutcome::Synced,
                EventSyncOutcome::Stale => NitcOutcome::Stale,
                EventSyncOutcome::AlreadySynced => NitcOutcome::AlreadySynced,
                EventSyncOutcome::NoLivePeriods => NitcOutcome::NoLivePeriods,
                EventSyncOutcome::Skipped(_) => NitcOutcome::Skipped,
            });
            let outcome = outcome?;
            Ok(json!({
                "ok": true,
                "type": "event_export",
                "nitc_event_id": event_id,
                "version": version,
                "outcome": format!("{:?}", outcome),
            }))
        }
        _ => bail!("not a command a queued message can ask for"),
    }
}

/// The structured `sqs_message` log line the Lambda's dashboards query.
fn log_sqs_message(msg_type: &str, msg_id: &str, result: &Result<Value>) {
    let (rru, wru, ddb_calls) = request_metrics::METRICS
        .try_with(|m| (m.read_units(), m.write_units(), m.ddb_calls()))
        .unwrap_or_default();
    match result {
        Ok(_) => tracing::info!(
            log_type = "sqs_message",
            consumer = "nitc-export",
            success = true,
            msg_type = msg_type,
            msg_id = %msg_id,
            rru = rru,
            wru = wru,
            ddb_calls = ddb_calls,
            "sqs message processed",
        ),
        Err(e) => tracing::error!(
            log_type = "sqs_message",
            consumer = "nitc-export",
            success = false,
            msg_type = msg_type,
            msg_id = %msg_id,
            error = %e,
            rru = rru,
            wru = wru,
            ddb_calls = ddb_calls,
            "sqs message failed",
        ),
    }
}

fn print_assign_outcome(period_id: &str, outcome: &PeriodAssignOutcome) {
    match outcome {
        PeriodAssignOutcome::Assigned(event_id) => {
            println!("period {} → assigned to event {}", period_id, event_id)
        }
        PeriodAssignOutcome::Detached(event_id) => {
            println!("period {} → detached from event {}", period_id, event_id)
        }
        PeriodAssignOutcome::AlreadySynced => {
            println!("period {} → already synced", period_id)
        }
        PeriodAssignOutcome::Skipped(reason) => {
            println!("period {} → skipped ({})", period_id, reason)
        }
    }
}

async fn run_cli<D: crate::db::Handler>(
    command: NitcCommand,
    config: &NitcConfig,
    clients: &nitc_export::NitcClients<D>,
) -> Result<()> {
    match command {
        NitcCommand::AssignPeriod { period_id } => {
            let result = nitc_export::assign_period(&period_id, config, clients).await?;
            print_assign_outcome(&period_id, &result);
        }

        NitcCommand::AssignEventPeriods { event_id } => {
            let period_ids = clients.db.list_period_ids_for_nitc_event(&event_id).await?;
            println!(
                "event {} → {} period(s) to assign",
                event_id,
                period_ids.len()
            );
            for period_id in &period_ids {
                let result = nitc_export::assign_period(period_id, config, clients).await?;
                print_assign_outcome(period_id, &result);
            }
        }

        NitcCommand::SyncEvent { event_id, version } => {
            let outcome = nitc_export::sync_nitc_event(&event_id, version, config, clients).await?;
            match outcome {
                EventSyncOutcome::Synced(ses_id) => println!(
                    "event {} → synced https://beacon.ses.nsw.gov.au/nitc/{}",
                    event_id, ses_id
                ),
                EventSyncOutcome::Skipped(reason) => {
                    println!("event {} → skipped ({})", event_id, reason)
                }
                other => println!("event {} → {:?}", event_id, other),
            }
        }

        NitcCommand::BumpPeriod { period_id } => {
            if config.dry_run {
                println!(
                    "[dry-run] period {} → would bump its version and enqueue a Phase 1 SQS message",
                    period_id
                );
                return Ok(());
            }
            let new_version = clients.db.bump_period_version(&period_id).await?;
            sqs::enqueue_period_nitc_export(
                &clients.sqs.client,
                &clients.sqs.queue_url,
                &period_id,
            )
            .await?;
            println!(
                "period {} → bumped to version {}, Phase 1 SQS message enqueued",
                period_id, new_version
            );
        }

        NitcCommand::BumpEvent { event_id } => {
            if config.dry_run {
                println!(
                    "[dry-run] event {} → would bump its version and enqueue a Phase 2 SQS message",
                    event_id
                );
                return Ok(());
            }
            let new_version = clients.db.bump_nitc_event_version(&event_id).await?;
            sqs::enqueue_nitc_event_export(
                &clients.sqs.client,
                &clients.sqs.queue_url,
                &event_id,
                new_version,
            )
            .await?;
            println!(
                "event {} → bumped to version {}, Phase 2 SQS message enqueued",
                event_id, new_version
            );
        }

        NitcCommand::Backfill { location_id } => {
            let stats =
                nitc_export::backfill_unsynced_periods(location_id.as_deref(), config, clients)
                    .await?;
            println!(
                "locations checked: {}, periods enqueued: {}, periods already synced: {}, periods skipped (no NITC category): {}",
                stats.locations_checked,
                stats.periods_enqueued,
                stats.periods_already_synced,
                stats.periods_skipped_no_nitc_category
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(bodies: &[&str]) -> Value {
        json!({ "Records": bodies.iter().map(|b| json!({ "body": b })).collect::<Vec<_>>() })
    }

    #[test]
    fn a_period_export_message_assigns_that_period() {
        let command =
            command_from_sqs_event(&event(&[r#"{"type":"period_export","period_id":"P1"}"#]))
                .unwrap();
        assert!(matches!(command, NitcCommand::AssignPeriod { period_id } if period_id == "P1"));
    }

    #[test]
    fn an_event_export_message_syncs_that_event_at_its_version() {
        let command = command_from_sqs_event(&event(&[
            r#"{"type":"event_export","nitc_event_id":"E1","version":4}"#,
        ]))
        .unwrap();
        assert!(matches!(
            command,
            NitcCommand::SyncEvent { event_id, version: Some(4) } if event_id == "E1"
        ));
    }

    #[test]
    fn refuses_anything_but_one_known_message() {
        assert!(command_from_sqs_event(&event(&[])).is_err());
        assert!(command_from_sqs_event(&event(&[r#"{"type":"other"}"#])).is_err());
        assert!(command_from_sqs_event(&json!({})).is_err());
    }

    #[test]
    fn apply_and_the_global_flags_go_after_the_subcommand() {
        let (mode, args) = crate::job::parse_cli::<NitcExportJob, _, _>([
            "nitc-export",
            "backfill",
            "--apply",
            "--force",
        ])
        .unwrap();
        assert_eq!(mode, crate::job::Mode::Apply);
        assert!(args.force);
        assert!(matches!(
            args.command,
            NitcCommand::Backfill { location_id: None }
        ));
    }
}

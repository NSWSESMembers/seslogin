//! Member sync, as a [`Job`]: `seslogin-sync-members`, which consumes one location
//! per SQS message from the dispatcher, and the `sync-members` CLI.
//!
//! Every flag falls back to its environment variable. Two defaults differ by runner,
//! as they always have: SES ID adoption and the absence pass are **on** for the CLI,
//! matching production's environment, but **off** for the Lambda when its variable is
//! unset, so a Lambda that lost its configuration does not start deleting members.
//! The Lambda's mode is `SES_SYNC_DRY_RUN` (default: apply). [`member_sync::run`]
//! audits its writes as `system: member-sync`.

use anyhow::{Context, Result, anyhow};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::job::{Job, JobContext, Mode, Runner};
use crate::member_sync::{self, AbsencePolicy, RunStats, SyncConfig};
use crate::request_metrics;

pub struct MemberSyncJob;

#[derive(clap::Args)]
pub struct MemberSyncJobArgs {
    /// Adopt SES IDs for existing members when location+registration number match.
    /// On by default, matching production (SES_SYNC_ADOPT=true), so this is only
    /// needed to override SES_SYNC_ADOPT=false in the environment.
    #[arg(long, conflicts_with = "no_adopt")]
    pub adopt: bool,

    /// Disable SES ID adoption.
    #[arg(long)]
    pub no_adopt: bool,

    /// SES API base URL, for example https://example.ses.api
    #[arg(long)]
    pub ses_api_base_url: Option<String>,

    /// SES API key sent as x-api-key header.
    #[arg(long)]
    pub ses_api_key: Option<String>,

    /// DynamoDB table prefix (e.g. "seslogin-test-").
    #[arg(long)]
    pub db_prefix: Option<String>,

    /// Page size for SES /people calls.
    #[arg(long)]
    pub page_limit: Option<usize>,

    /// Max retries for transient SES failures.
    #[arg(long)]
    pub max_retries: Option<usize>,

    /// Optional location IDs to include, e.g. --location-id L1 --location-id L2
    #[arg(long = "location-id")]
    pub location_ids: Vec<String>,

    /// Abort apply mode when planned adopts+creates+updates+undeletes exceed this total.
    /// Absence marks and deletions are governed by the --absence-* caps instead.
    /// Defaults to production's SES_SYNC_MAX_MUTATIONS (100).
    #[arg(long)]
    pub max_mutations: Option<usize>,

    /// Enable soft-deleting members who have stopped appearing in their location's SES
    /// payload. On by default, matching production (SES_SYNC_ABSENCE_ENABLED=true).
    #[arg(long, action = clap::ArgAction::Set)]
    pub absence_enabled: Option<bool>,

    /// Seconds a member must be continuously absent from SES before being soft-deleted.
    #[arg(long)]
    pub absence_grace_secs: Option<u64>,

    /// Always allow at least this many absence candidates per location.
    #[arg(long)]
    pub absence_min: Option<usize>,

    /// Above the floor, cap absence candidates at this percentage of the synced roster.
    #[arg(long)]
    pub absence_percent: Option<usize>,

    /// Suppress absence deletions when the location's previous successful sync is older
    /// than this many seconds.
    #[arg(long)]
    pub absence_max_sync_staleness_secs: Option<u64>,
}

/// What a run synced, for the Lambda's response.
pub struct MemberSyncOutput {
    pub location_ids: Vec<String>,
    pub mode: Mode,
    pub stats: RunStats,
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

#[derive(Deserialize)]
struct SyncMessage {
    location_id: String,
}

/// The one location an SQS event asks to sync. The queue's batch size is 1, so any
/// other number of records is refused rather than half-handled.
pub fn location_from_sqs_event(event: &Value) -> Result<String> {
    let event = SqsEvent::deserialize(event).context("Failed to parse SQS event")?;
    let [record] = event.records.as_slice() else {
        return Err(anyhow!(
            "Expected exactly 1 SQS record, got {}",
            event.records.len()
        ));
    };
    let message: SyncMessage =
        serde_json::from_str(&record.body).context("Failed to parse SQS message body")?;
    Ok(message.location_id)
}

fn env_usize(key: &str) -> Option<usize> {
    std::env::var(key).ok().and_then(|v| v.parse().ok())
}

fn env_u64(key: &str) -> Option<u64> {
    std::env::var(key).ok().and_then(|v| v.parse().ok())
}

/// `1/true/yes/y` or `0/false/no/n`, any case; anything else (or unset) is `None`.
fn env_bool(key: &str) -> Option<bool> {
    std::env::var(key)
        .ok()
        .and_then(|v| match v.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" | "y" => Some(true),
            "0" | "false" | "no" | "n" => Some(false),
            _ => None,
        })
}

fn sync_config(ctx: &JobContext, args: MemberSyncJobArgs) -> Result<SyncConfig> {
    let required = |flag: Option<String>, key: &str| {
        flag.or_else(|| std::env::var(key).ok())
            .ok_or_else(|| anyhow!("{key} is required (flag or env var)"))
    };
    // The CLI's defaults match production's environment; the Lambda's stay off.
    let cli = ctx.runner == Runner::Cli;
    let adopt = if args.adopt {
        true
    } else if args.no_adopt {
        false
    } else {
        env_bool("SES_SYNC_ADOPT").unwrap_or(cli)
    };
    let defaults = AbsencePolicy::default();
    let absence = AbsencePolicy {
        enabled: args
            .absence_enabled
            .or_else(|| env_bool("SES_SYNC_ABSENCE_ENABLED"))
            .unwrap_or(cli),
        grace_secs: args
            .absence_grace_secs
            .or_else(|| env_u64("SES_SYNC_ABSENCE_GRACE_SECS"))
            .unwrap_or(defaults.grace_secs),
        min_candidates: args
            .absence_min
            .or_else(|| env_usize("SES_SYNC_ABSENCE_MIN"))
            .unwrap_or(defaults.min_candidates),
        max_candidate_percent: args
            .absence_percent
            .or_else(|| env_usize("SES_SYNC_ABSENCE_PERCENT"))
            .unwrap_or(defaults.max_candidate_percent),
        max_sync_staleness_secs: args
            .absence_max_sync_staleness_secs
            .or_else(|| env_u64("SES_SYNC_MAX_SYNC_STALENESS_SECS"))
            .unwrap_or(defaults.max_sync_staleness_secs),
    };
    Ok(SyncConfig {
        dry_run: ctx.mode.is_dry_run(),
        adopt,
        ses_api_base_url: required(args.ses_api_base_url, "SES_API_BASE_URL")?,
        ses_api_key: required(args.ses_api_key, "SES_API_KEY")?,
        db_prefix: required(
            args.db_prefix.or_else(|| ctx.db_prefix.clone()),
            "DB_PREFIX",
        )?,
        page_limit: args
            .page_limit
            .or_else(|| env_usize("SES_PAGE_LIMIT"))
            .unwrap_or(100),
        max_retries: args
            .max_retries
            .or_else(|| env_usize("SES_SYNC_MAX_RETRIES"))
            .unwrap_or(3),
        location_ids: args.location_ids,
        max_mutations: args
            .max_mutations
            .or_else(|| env_usize("SES_SYNC_MAX_MUTATIONS"))
            .unwrap_or(100),
        absence,
    })
}

impl Job for MemberSyncJob {
    const NAME: &'static str = "sync-members";
    const ABOUT: &'static str = "Sync members from SES into seslogin";
    const APPLY_HELP: &'static str = "Write the planned changes to the DB. Without it this \
        is a dry run, which computes and prints the changes without writing";
    type Args = MemberSyncJobArgs;
    type Output = MemberSyncOutput;

    fn lambda_args(event: &Value) -> Result<MemberSyncJobArgs> {
        Ok(MemberSyncJobArgs {
            adopt: false,
            no_adopt: false,
            ses_api_base_url: None,
            ses_api_key: None,
            db_prefix: None,
            page_limit: None,
            max_retries: None,
            location_ids: vec![location_from_sqs_event(event)?],
            max_mutations: None,
            absence_enabled: None,
            absence_grace_secs: None,
            absence_min: None,
            absence_percent: None,
            absence_max_sync_staleness_secs: None,
        })
    }

    fn lambda_mode() -> Mode {
        if env_bool("SES_SYNC_DRY_RUN").unwrap_or(false) {
            Mode::DryRun
        } else {
            Mode::Apply
        }
    }

    fn lambda_response(output: &MemberSyncOutput) -> Value {
        let stats = &output.stats;
        json!({
            "ok": true,
            "location_id": output.location_ids.first(),
            "mode": output.mode.label(),
            "processed_locations": stats.processed_locations,
            "skipped_locations": stats.skipped_locations,
            "ses_people_seen": stats.ses_people_seen,
            "adopts": stats.adopts,
            "creates": stats.creates,
            "updates": stats.updates,
            "undeletes": stats.undeletes,
            "soft_deletes": stats.soft_deletes,
            "noops": stats.noops,
            "blocked_manual_conflicts": stats.blocked_manual_conflicts,
            "total_mutations": stats.total_mutations(),
            "ses_deleted_flags_seen": stats.ses_deleted_flags_seen,
            "missing_marked": stats.missing_marked,
            "missing_cleared": stats.missing_cleared,
            "missing_waiting": stats.missing_waiting,
            "absence_deletes_suppressed": stats.absence_deletes_suppressed,
            "absence_skipped_locations": stats.absence_skipped_locations,
            "capability_tag_updates": stats.capability_tag_updates,
        })
    }

    async fn run(ctx: &JobContext, args: MemberSyncJobArgs) -> Result<MemberSyncOutput> {
        let config = sync_config(ctx, args)?;
        let location_ids = config.location_ids.clone();
        let (adopt, absence) = (config.adopt, config.absence.enabled);
        let result = member_sync::run(config).await;
        match ctx.runner {
            Runner::Lambda => log_sqs_message(ctx, &location_ids, &result),
            Runner::Cli => {
                if let Ok(stats) = &result {
                    print_summary(ctx, adopt, absence, stats);
                }
            }
        }
        Ok(MemberSyncOutput {
            location_ids,
            mode: ctx.mode,
            stats: result?,
        })
    }
}

/// The structured `sqs_message` log line the Lambda's dashboards query.
fn log_sqs_message(ctx: &JobContext, location_ids: &[String], result: &Result<RunStats>) {
    let location_id = location_ids.first().map(String::as_str).unwrap_or_default();
    let (rru, wru, ddb_calls) = request_metrics::METRICS
        .try_with(|m| (m.read_units(), m.write_units(), m.ddb_calls()))
        .unwrap_or_default();
    match result {
        Ok(stats) => tracing::info!(
            log_type = "sqs_message",
            consumer = "sync-members",
            success = true,
            location_id = %location_id,
            mode = ctx.mode.label(),
            processed_locations = stats.processed_locations,
            skipped_locations = stats.skipped_locations,
            ses_people_seen = stats.ses_people_seen,
            adopts = stats.adopts,
            creates = stats.creates,
            updates = stats.updates,
            undeletes = stats.undeletes,
            soft_deletes = stats.soft_deletes,
            blocked_manual_conflicts = stats.blocked_manual_conflicts,
            total_mutations = stats.total_mutations(),
            ses_deleted_flags_seen = stats.ses_deleted_flags_seen,
            missing_marked = stats.missing_marked,
            missing_cleared = stats.missing_cleared,
            missing_waiting = stats.missing_waiting,
            absence_deletes_suppressed = stats.absence_deletes_suppressed,
            absence_skipped_locations = stats.absence_skipped_locations,
            capability_tag_updates = stats.capability_tag_updates,
            rru = rru,
            wru = wru,
            ddb_calls = ddb_calls,
            "sqs message processed",
        ),
        Err(e) => tracing::error!(
            log_type = "sqs_message",
            consumer = "sync-members",
            success = false,
            location_id = %location_id,
            error = %e,
            rru = rru,
            wru = wru,
            ddb_calls = ddb_calls,
            "sqs message failed",
        ),
    }
}

fn print_summary(ctx: &JobContext, adopt: bool, absence: bool, stats: &RunStats) {
    println!(
        "sync complete mode={} adopt={} absence={} processed_locations={} skipped_locations={} ses_people_seen={} adopts={} creates={} updates={} undeletes={} soft_deletes={} noops={} blocked_manual_conflicts={} total_mutations={} ses_deleted_flags_seen={} missing_marked={} missing_cleared={} missing_waiting={} absence_deletes_suppressed={} absence_skipped_locations={} capability_tag_updates={}",
        ctx.mode.label(),
        adopt,
        absence,
        stats.processed_locations,
        stats.skipped_locations,
        stats.ses_people_seen,
        stats.adopts,
        stats.creates,
        stats.updates,
        stats.undeletes,
        stats.soft_deletes,
        stats.noops,
        stats.blocked_manual_conflicts,
        stats.total_mutations(),
        stats.ses_deleted_flags_seen,
        stats.missing_marked,
        stats.missing_cleared,
        stats.missing_waiting,
        stats.absence_deletes_suppressed,
        stats.absence_skipped_locations,
        stats.capability_tag_updates,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(bodies: &[&str]) -> Value {
        json!({ "Records": bodies.iter().map(|b| json!({ "body": b })).collect::<Vec<_>>() })
    }

    #[test]
    fn reads_the_one_location_from_an_sqs_event() {
        let id = location_from_sqs_event(&event(&[r#"{"location_id":"L1"}"#])).unwrap();
        assert_eq!(id, "L1");
    }

    #[test]
    fn refuses_anything_but_one_well_formed_record() {
        assert!(location_from_sqs_event(&event(&[])).is_err());
        assert!(
            location_from_sqs_event(&event(&[
                r#"{"location_id":"L1"}"#,
                r#"{"location_id":"L2"}"#
            ]))
            .is_err()
        );
        assert!(location_from_sqs_event(&event(&["not json"])).is_err());
        assert!(location_from_sqs_event(&json!({})).is_err());
    }
}

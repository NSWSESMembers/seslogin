//! The offline alert job: emails the people a unit's Admins chose when one of its
//! kiosks stops checking in, and once more when it is back.
//!
//! Every few minutes it scans the session table (small, so a scan is cheap) and
//! compares each kiosk's `last_contact` with its threshold
//! ([`offline_alert::effective_after_secs`]). Nothing on the GraphQL path takes part:
//! kiosks only keep `last_contact` fresh, as they always have.
//!
//! Load-bearing properties:
//!
//! * **One alert per outage.** The `last_contact` an alert was sent about is recorded
//!   on the session row (`offline_alerted_last_contact`), conditional on the kiosk not
//!   having checked in since it was read, *before* the email goes. A newer
//!   `last_contact` later means the kiosk is back: the record is cleared, again
//!   conditionally, and one "back online" email goes. If every offline email fails the
//!   record is removed again, so the next run retries.
//! * **Access is checked at send time.** Each recipient is re-read just before their
//!   email and skipped unless still enabled with a role at the kiosk's unit. Being on
//!   the list proves nothing.
//! * **Our own outages are not the kiosks'.** If no kiosk anywhere, in any
//!   environment, has checked in for [`GLOBAL_QUIET_SECS`], the fault is far more
//!   likely ours than every unit's at once: the run emails nobody and reports
//!   [`GlobalQuiet`] for the Lambda to raise one SNS alert. This is deliberately never
//!   judged per environment: every preprod kiosk going quiet while prod is fine is
//!   exactly the bad push these emails are for.
//!
//! Emails go out at any hour.
//!
//! Structured like [`crate::open_period_notice`]: `run` takes an injected
//! `db::Handler` and `mail::Handler`, driven by [`OfflineJob`]: the
//! `seslogin-kiosk-offline` Lambda and the `kiosk-offline` CLI (a dry run unless
//! `--apply`).

use anyhow::Result;
use std::collections::HashMap;
use tracing::{error, info, warn};

use crate::db::{self, Session, SessionUpdateShape};
use crate::job::{Job, JobContext, Runner};
use crate::{base_url, clock, mail, offline_alert};

/// No kiosk anywhere checking in for this long is treated as our outage, not theirs.
/// Well past prod's longest normal gap (16.5 min) so a quiet moment can't trip it.
pub const GLOBAL_QUIET_SECS: u64 = 30 * 60;

/// [`GLOBAL_QUIET_SECS`] is only judged with at least this many kiosks to judge by:
/// with one or two, all of them being off is ordinary, and their admins want to know.
pub const GLOBAL_MIN_KIOSKS: usize = 5;

/// Sessions read per scan page.
const SCAN_PAGE_LIMIT: i32 = 500;

const GLOBAL_STATE_ID: &str = "kiosk_offline_global";
const GLOBAL_STATE_KIND: &str = "kiosk_offline_global";
const GLOBAL_STATE_TTL_S: u64 = 30 * 24 * 3600;

/// The kiosk offline alerts, as a [`Job`]: `seslogin-kiosk-offline`, scheduled every
/// 5 minutes, and the `kiosk-offline` CLI.
///
/// The SNS alert for every kiosk going quiet at once is only ever sent by the Lambda,
/// so a run by hand can never page anyone; the CLI prints it instead.
pub struct OfflineJob;

#[derive(clap::Args)]
pub struct OfflineJobArgs {
    /// Only consider this kiosk (session ID).
    #[arg(long)]
    pub session_id: Option<String>,

    /// Evaluate as though it were this Unix timestamp. Dry run only: what is recorded
    /// must carry real times.
    #[arg(long, conflicts_with = "apply")]
    pub now: Option<u64>,

    /// Send every email to this address instead of the recipient's.
    #[arg(long)]
    pub override_to: Option<String>,
}

impl Job for OfflineJob {
    const NAME: &'static str = "kiosk-offline";
    const ABOUT: &'static str = "Run the kiosk offline alert job manually";
    const APPLY_HELP: &'static str = "Send the emails and record them. Without it this is \
        a dry run, which prints the emails to stdout instead";
    type Args = OfflineJobArgs;
    type Output = JobStats;

    fn lambda_args(_event: &serde_json::Value) -> Result<OfflineJobArgs> {
        Ok(OfflineJobArgs {
            session_id: None,
            now: None,
            override_to: None,
        })
    }

    fn lambda_response(stats: &JobStats) -> serde_json::Value {
        serde_json::json!({
            "ok": stats.global_quiet.is_none(),
            "sentOffline": stats.sent_offline,
            "sentBackOnline": stats.sent_back_online,
            "globalQuiet": stats.global_quiet.is_some(),
        })
    }

    async fn run(ctx: &JobContext, args: OfflineJobArgs) -> Result<JobStats> {
        // Writable when applying: the one-alert-per-outage record is a write to the
        // session row.
        let db = ctx.dynamodb().await?;
        let mailer = crate::sesmail::Mailer::new().await;
        let job = JobArgs {
            now: args.now.unwrap_or_else(clock::now_sec),
            dry_run: ctx.mode.is_dry_run(),
            session_id_filter: args.session_id,
            override_to: args.override_to,
        };

        let started = std::time::Instant::now();
        let stats = run(&db, &mailer, &job).await?;
        log_stats(&stats, started.elapsed().as_millis());

        // Every kiosk quiet at once is almost certainly our outage, so it pages us
        // once instead of emailing every unit.
        if let Some(quiet) = &stats.global_quiet {
            match ctx.runner {
                Runner::Lambda if !quiet.already_alerted => {
                    let topic_arn = std::env::var("SNS_TOPIC_ARN")
                        .map_err(|_| anyhow::anyhow!("SNS_TOPIC_ARN must be set"))?;
                    crate::job::publish_sns(
                        &topic_arn,
                        "SESLogin: no kiosk has checked in",
                        &global_alert_message(quiet, job.now),
                    )
                    .await?;
                    record_global_alert(&db, quiet, job.now).await?;
                }
                Runner::Lambda => {}
                Runner::Cli => println!(
                    "--- No kiosk anywhere has checked in recently; the Lambda would {}alert SNS: ---\n{}",
                    if quiet.already_alerted { "not " } else { "" },
                    global_alert_message(quiet, job.now),
                ),
            }
        }

        // Fail the run, so the alarm on the Lambda's errors fires. A retry is safe:
        // every alert that went out is recorded, and one nobody received was forgotten
        // so it is tried again.
        if stats.failures() > 0 {
            anyhow::bail!(
                "{} unreadable kiosk(s), {} email(s) not sent, {} other failure(s)",
                stats.unreadable,
                stats.send_failures,
                stats.other_failures,
            );
        }
        Ok(stats)
    }
}

pub struct JobArgs {
    pub now: u64,
    pub dry_run: bool,
    /// Only consider this kiosk (session id). The global check still looks at all.
    pub session_id_filter: Option<String>,
    /// Send every email here instead of to the recipient.
    pub override_to: Option<String>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct JobStats {
    pub scanned: usize,
    pub unreadable: usize,
    /// Kiosks with alerts on.
    pub watched: usize,
    /// Kiosks found newly offline.
    pub offline: usize,
    /// Kiosks found back after an alert.
    pub back_online: usize,
    /// Kiosks still offline and already alerted.
    pub still_offline: usize,
    /// Records cleared without an email: the kiosk came back after alerts were turned off.
    pub cleared_silently: usize,
    /// Checked in, alerted or changed between the scan and the write.
    pub skipped_changed: usize,
    pub sent_offline: usize,
    pub sent_back_online: usize,
    /// Recipients skipped at send time: gone, disabled, or no role at the unit.
    pub skipped_recipients: usize,
    pub send_failures: usize,
    /// Reads or bookkeeping writes that failed.
    pub other_failures: usize,
    /// Set when no kiosk anywhere has checked in recently; nothing was emailed.
    pub global_quiet: Option<GlobalQuiet>,
}

impl JobStats {
    pub fn failures(&self) -> usize {
        self.unreadable + self.send_failures + self.other_failures
    }
}

/// No kiosk has checked in for [`GLOBAL_QUIET_SECS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GlobalQuiet {
    /// The newest `last_contact` of any kiosk: when the quiet began.
    pub newest_contact: u64,
    pub kiosks: usize,
    /// Whether an SNS alert was already sent for this quiet spell (see
    /// [`record_global_alert`]).
    pub already_alerted: bool,
}

pub fn log_stats(stats: &JobStats, duration_ms: u128) {
    info!(
        log_type = "kiosk_offline",
        scanned = stats.scanned,
        unreadable = stats.unreadable,
        watched = stats.watched,
        offline = stats.offline,
        back_online = stats.back_online,
        still_offline = stats.still_offline,
        cleared_silently = stats.cleared_silently,
        skipped_changed = stats.skipped_changed,
        sent_offline = stats.sent_offline,
        sent_back_online = stats.sent_back_online,
        skipped_recipients = stats.skipped_recipients,
        send_failures = stats.send_failures,
        other_failures = stats.other_failures,
        global_quiet = stats.global_quiet.is_some(),
        duration_ms = duration_ms,
        "kiosk offline run complete"
    );
}

// ── Pure helpers ────────────────────────────────────────────────────────────

/// What a run does about one kiosk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Not a kiosk that can be offline: deleted, retired, replaced, never set up or
    /// never seen. Or alerts are off and nothing is recorded.
    Ignore,
    /// Alerts on, and checked in recently enough.
    Healthy,
    /// Alerts on and past its threshold: alert about this `last_contact`.
    Offline { last_contact: u64 },
    /// Alerted about `alerted`, and still not back.
    StillOffline,
    /// Alerted about `alerted`, and has checked in since: say it's back.
    BackOnline { alerted: u64, last_contact: u64 },
    /// Alerted about `alerted` and back, but alerts are now off: forget it quietly.
    ClearSilently { alerted: u64 },
}

/// Whether a kiosk counts for alerting at all: a working kiosk that holds a key and
/// has checked in at least once.
fn watchable(session: &Session) -> Option<u64> {
    if !session.is_live() || session.retired_at.is_some() || session.key_fingerprint.is_none() {
        return None;
    }
    session.last_contact
}

pub fn decide(session: &Session, now: u64) -> Decision {
    let Some(last_contact) = watchable(session) else {
        return Decision::Ignore;
    };
    let settings = &session.offline_alert;
    if let Some(alerted) = settings.alerted_last_contact {
        return if last_contact > alerted {
            if settings.enabled {
                Decision::BackOnline {
                    alerted,
                    last_contact,
                }
            } else {
                Decision::ClearSilently { alerted }
            }
        } else {
            Decision::StillOffline
        };
    }
    if !settings.enabled {
        return Decision::Ignore;
    }
    if now.saturating_sub(last_contact) >= offline_alert::effective_after_secs(session) {
        Decision::Offline { last_contact }
    } else {
        Decision::Healthy
    }
}

/// The newest `last_contact` of all working kiosks, and how many there are, if that
/// many have all been quiet for [`GLOBAL_QUIET_SECS`].
pub fn global_quiet(sessions: &[Session], now: u64) -> Option<(u64, usize)> {
    let contacts: Vec<u64> = sessions.iter().filter_map(watchable).collect();
    let newest = *contacts.iter().max()?;
    (contacts.len() >= GLOBAL_MIN_KIOSKS && now.saturating_sub(newest) >= GLOBAL_QUIET_SECS)
        .then_some((newest, contacts.len()))
}

/// "3 hours 5 minutes", "45 minutes", "2 days 4 hours": how long ago, roughly.
pub fn describe_duration(secs: u64) -> String {
    let plural = |n: u64, unit: &str| {
        if n == 1 {
            format!("1 {unit}")
        } else {
            format!("{n} {unit}s")
        }
    };
    let (days, hours, minutes) = (secs / 86_400, secs % 86_400 / 3600, secs % 3600 / 60);
    match (days, hours, minutes) {
        (0, 0, m) => plural(m, "minute"),
        (0, h, 0) => plural(h, "hour"),
        (0, h, m) => format!("{} {}", plural(h, "hour"), plural(m, "minute")),
        (d, 0, _) => plural(d, "day"),
        (d, h, _) => format!("{} {}", plural(d, "day"), plural(h, "hour")),
    }
}

fn format_sydney(ts: u64) -> String {
    chrono::DateTime::from_timestamp(ts as i64, 0)
        .unwrap_or_default()
        .with_timezone(&chrono_tz::Australia::Sydney)
        .format("%a %-d %b %Y, %H:%M")
        .to_string()
}

/// The kiosk's page on the admin site. Session ids are alphanumeric.
pub fn kiosk_url(session_id: &str) -> String {
    format!(
        "{}/admin/sessions/{session_id}",
        base_url::web_base_url().trim_end_matches('/'),
    )
}

pub struct Email {
    pub subject: String,
    pub body: String,
}

const FOOTER: &str = "You are getting this because an Admin of the unit chose you to hear \
when this kiosk goes offline. Any Admin of the unit can change who is emailed on the \
kiosk's page.";

pub fn offline_email(
    kiosk_name: &str,
    unit_name: &str,
    last_contact: u64,
    now: u64,
    url: &str,
) -> Email {
    Email {
        subject: format!("Kiosk offline: {kiosk_name} at {unit_name}"),
        body: format!(
            "The kiosk \"{kiosk_name}\" at {unit_name} has not checked in with SESLogin \
             since {} ({} ago).\n\n\
             It may be switched off, have lost its network connection, or need someone \
             to look at it.\n\n\
             We'll email you once more when it is back online.\n\n\
             Kiosk: {url}\n\n\
             {FOOTER}\n",
            format_sydney(last_contact),
            describe_duration(now.saturating_sub(last_contact)),
        ),
    }
}

pub fn back_online_email(
    kiosk_name: &str,
    unit_name: &str,
    alerted: u64,
    last_contact: u64,
    url: &str,
) -> Email {
    Email {
        subject: format!("Kiosk back online: {kiosk_name} at {unit_name}"),
        body: format!(
            "The kiosk \"{kiosk_name}\" at {unit_name} checked in with SESLogin again at \
             {}. It had not been seen since {}.\n\n\
             Kiosk: {url}\n\n\
             {FOOTER}\n",
            format_sydney(last_contact),
            format_sydney(alerted),
        ),
    }
}

// ── The run ─────────────────────────────────────────────────────────────────

pub async fn run(
    db: &impl db::Handler,
    mailer: &impl mail::Handler,
    args: &JobArgs,
) -> Result<JobStats> {
    let mut stats = JobStats::default();
    let sessions = scan_all(db, &mut stats).await?;

    if let Some((newest_contact, kiosks)) = global_quiet(&sessions, args.now) {
        let already_alerted = global_alert_sent(db, newest_contact).await?;
        error!(
            newest_contact,
            kiosks,
            already_alerted,
            "kiosk offline: no kiosk anywhere has checked in recently, emailing nobody"
        );
        stats.global_quiet = Some(GlobalQuiet {
            newest_contact,
            kiosks,
            already_alerted,
        });
        return Ok(stats);
    }

    let mut due = Vec::new();
    for session in sessions {
        if args
            .session_id_filter
            .as_ref()
            .is_some_and(|id| *id != session.id)
        {
            continue;
        }
        if session.offline_alert.enabled && watchable(&session).is_some() {
            stats.watched += 1;
        }
        match decide(&session, args.now) {
            Decision::Ignore | Decision::Healthy => {}
            Decision::StillOffline => stats.still_offline += 1,
            decision => due.push((session, decision)),
        }
    }
    if due.is_empty() {
        return Ok(stats);
    }

    let location_ids: Vec<&str> = due.iter().map(|(s, _)| s.location_id.as_str()).collect();
    let unit_names: HashMap<String, String> = db
        .get_locations(&location_ids)
        .await?
        .into_iter()
        .flatten()
        .map(|l| (l.id, l.name))
        .collect();

    for (session, decision) in &due {
        let unit_name = unit_names
            .get(&session.location_id)
            .map_or("its unit", String::as_str);
        if let Err(e) = act(db, mailer, args, session, *decision, unit_name, &mut stats).await {
            error!("kiosk offline: kiosk {}: {e:#}", session.id);
            stats.other_failures += 1;
        }
    }
    Ok(stats)
}

async fn scan_all(db: &impl db::Handler, stats: &mut JobStats) -> Result<Vec<Session>> {
    let mut sessions = Vec::new();
    let mut cursor = None;
    loop {
        let page = db.scan_sessions(cursor, SCAN_PAGE_LIMIT).await?;
        for row in page.rows {
            stats.scanned += 1;
            match row {
                Ok(session) => sessions.push(session),
                Err(e) => {
                    error!("kiosk offline: skipping unreadable session row: {e}");
                    stats.unreadable += 1;
                }
            }
        }
        cursor = page.next;
        if cursor.is_none() {
            return Ok(sessions);
        }
    }
}

async fn act(
    db: &impl db::Handler,
    mailer: &impl mail::Handler,
    args: &JobArgs,
    scanned: &Session,
    decision: Decision,
    unit_name: &str,
    stats: &mut JobStats,
) -> Result<()> {
    // The scan is eventually consistent and a few seconds old: decide again on the row
    // as it is now, and only go on if the answer is the same.
    let Some(session) = db.get_session_consistent(&scanned.id).await? else {
        stats.skipped_changed += 1;
        return Ok(());
    };
    if decide(&session, args.now) != decision || session.location_id != scanned.location_id {
        stats.skipped_changed += 1;
        return Ok(());
    }
    let url = kiosk_url(&session.id);

    match decision {
        Decision::Offline { last_contact } => {
            stats.offline += 1;
            let email = offline_email(&session.name, unit_name, last_contact, args.now, &url);
            if args.dry_run {
                send_to_recipients(db, mailer, args, &session, &email, stats).await?;
                return Ok(());
            }
            // Recorded first, conditional on no check-in since: a kiosk that came back
            // a moment ago fails here instead of being reported offline.
            match db
                .update_session(
                    &session.id,
                    SessionUpdateShape::OfflineAlerted { last_contact },
                )
                .await
            {
                Ok(_) => {}
                Err(db::Error::NotFound(_)) => {
                    stats.skipped_changed += 1;
                    return Ok(());
                }
                Err(e) => return Err(e.into()),
            }
            let outcome = send_to_recipients(db, mailer, args, &session, &email, stats).await?;
            stats.sent_offline += outcome.sent;
            if outcome.sent == 0 && outcome.failed > 0 {
                // Nobody heard: forget it, so the next run tries again.
                db.update_session(
                    &session.id,
                    SessionUpdateShape::OfflineAlertCleared { last_contact },
                )
                .await?;
            }
        }
        Decision::BackOnline {
            alerted,
            last_contact,
        } => {
            stats.back_online += 1;
            let email = back_online_email(&session.name, unit_name, alerted, last_contact, &url);
            if args.dry_run {
                send_to_recipients(db, mailer, args, &session, &email, stats).await?;
                return Ok(());
            }
            match db
                .update_session(
                    &session.id,
                    SessionUpdateShape::OfflineAlertCleared {
                        last_contact: alerted,
                    },
                )
                .await
            {
                Ok(_) => {}
                Err(db::Error::NotFound(_)) => {
                    stats.skipped_changed += 1;
                    return Ok(());
                }
                Err(e) => return Err(e.into()),
            }
            let outcome = send_to_recipients(db, mailer, args, &session, &email, stats).await?;
            stats.sent_back_online += outcome.sent;
        }
        Decision::ClearSilently { alerted } => {
            stats.cleared_silently += 1;
            if args.dry_run {
                println!(
                    "--- DRY RUN: would forget the offline alert for kiosk {} (alerts are off) ---",
                    session.id
                );
                return Ok(());
            }
            match db
                .update_session(
                    &session.id,
                    SessionUpdateShape::OfflineAlertCleared {
                        last_contact: alerted,
                    },
                )
                .await
            {
                Ok(_) | Err(db::Error::NotFound(_)) => {}
                Err(e) => return Err(e.into()),
            }
        }
        Decision::Ignore | Decision::Healthy | Decision::StillOffline => {}
    }
    Ok(())
}

#[derive(Default)]
struct SendOutcome {
    sent: usize,
    failed: usize,
}

/// Email everyone on the kiosk's list who still qualifies, each re-read first.
async fn send_to_recipients(
    db: &impl db::Handler,
    mailer: &impl mail::Handler,
    args: &JobArgs,
    session: &Session,
    email: &Email,
    stats: &mut JobStats,
) -> Result<SendOutcome> {
    let mut outcome = SendOutcome::default();
    for user_id in &session.offline_alert.user_ids {
        let user = db.get_users(&[user_id]).await?.into_iter().next().flatten();
        let Some(user) = user.filter(|u| offline_alert::user_qualifies(u, &session.location_id))
        else {
            info!(
                session_id = %session.id,
                user_id,
                "kiosk offline: skipping a recipient who no longer qualifies"
            );
            stats.skipped_recipients += 1;
            continue;
        };
        let to = args.override_to.as_deref().unwrap_or(&user.email);
        if args.dry_run {
            println!(
                "--- DRY RUN: would send to {to} about kiosk {} ---",
                session.id
            );
            println!("Subject: {}", email.subject);
            println!("{}", email.body);
            println!("--- END ---");
            outcome.sent += 1;
            continue;
        }
        info!(session_id = %session.id, user_id, subject = %email.subject, "kiosk offline: sending");
        match mailer
            .send_plain_text(
                crate::mail::EmailKind::KioskOffline,
                to,
                &email.subject,
                &email.body,
            )
            .await
        {
            Ok(()) => outcome.sent += 1,
            Err(e) => {
                warn!(
                    "kiosk offline: failed to email user {user_id} about kiosk {}: {e:#}",
                    session.id
                );
                outcome.failed += 1;
                stats.send_failures += 1;
            }
        }
    }
    Ok(outcome)
}

// ── The global alert marker ─────────────────────────────────────────────────

#[derive(serde::Serialize, serde::Deserialize)]
struct GlobalPayload {
    newest_contact: u64,
}

/// Whether the SNS alert for the quiet spell that began at `newest_contact` was sent.
/// A corrupt marker counts as sent: one missed page beats one every five minutes.
async fn global_alert_sent(db: &impl db::Handler, newest_contact: u64) -> Result<bool> {
    let Some(state) = db.get_ephemeral_state(GLOBAL_STATE_ID).await? else {
        return Ok(false);
    };
    if state.kind != GLOBAL_STATE_KIND {
        return Ok(true);
    }
    Ok(serde_json::from_str::<GlobalPayload>(&state.payload)
        .map_or(true, |p| p.newest_contact == newest_contact))
}

/// Record that the SNS alert for [`GlobalQuiet`] went out, so the next runs of the
/// same quiet spell don't repeat it. Call after sending it.
pub async fn record_global_alert(
    db: &impl db::Handler,
    quiet: &GlobalQuiet,
    now: u64,
) -> Result<()> {
    let payload = serde_json::to_string(&GlobalPayload {
        newest_contact: quiet.newest_contact,
    })?;
    db.put_ephemeral_state(
        GLOBAL_STATE_ID,
        GLOBAL_STATE_KIND,
        &payload,
        now + GLOBAL_STATE_TTL_S,
    )
    .await?;
    Ok(())
}

/// The SNS alert's text for [`GlobalQuiet`].
pub fn global_alert_message(quiet: &GlobalQuiet, now: u64) -> String {
    format!(
        "None of the {} working kiosks, in any environment, has checked in with SESLogin \
         since {} ({} ago).\n\n\
         That is far more likely to be a fault on our side (the API, its database or the \
         network in front of it) than every unit's kiosk at once, so no offline alert \
         emails are being sent until a kiosk checks in again.",
        quiet.kiosks,
        format_sydney(quiet.newest_contact),
        describe_duration(now.saturating_sub(quiet.newest_contact)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client_info::ClientInfo;
    use crate::db::OfflineAlert;

    const NOW: u64 = 1_800_000_000;
    const MIN: u64 = 60;

    fn kiosk(last_contact: Option<u64>, enabled: bool, alerted: Option<u64>) -> Session {
        Session {
            id: "k1".into(),
            name: "Front desk".into(),
            location_id: "loc-a".into(),
            active: true,
            last_contact,
            client_version: None,
            client_info: Some(ClientInfo {
                env: Some("prod".into()),
                ..Default::default()
            }),
            client_info_updated_at: None,
            config: Default::default(),
            healthcheck_url: None,
            key_fingerprint: Some("fp".into()),
            key_expires_at: Some(NOW + 14 * 86_400),
            key_released_at: None,
            retired_at: None,
            version: 1,
            offline_alert: OfflineAlert {
                enabled,
                after_secs: None,
                user_ids: vec!["u1".into()],
                alerted_last_contact: alerted,
            },
            created_at: None,
            updated_at: None,
        }
    }

    #[test]
    fn a_kiosk_is_offline_once_past_its_threshold() {
        assert_eq!(
            decide(&kiosk(Some(NOW - 29 * MIN), true, None), NOW),
            Decision::Healthy
        );
        assert_eq!(
            decide(&kiosk(Some(NOW - 30 * MIN), true, None), NOW),
            Decision::Offline {
                last_contact: NOW - 30 * MIN
            }
        );
        // Off: never alerted.
        assert_eq!(
            decide(&kiosk(Some(NOW - 30 * MIN), false, None), NOW),
            Decision::Ignore
        );
    }

    #[test]
    fn a_healthy_prod_kiosk_never_alerts_even_after_a_failed_check_in() {
        // Longest normal gap: a 15 min ±10% interval, plus a failed check-in retried
        // within 2 min. Leaves `last_contact` at most ~18.5 min old.
        let gap = 15 * MIN * 11 / 10 + 2 * MIN;
        assert_eq!(
            decide(&kiosk(Some(NOW - gap), true, None), NOW),
            Decision::Healthy
        );
    }

    #[test]
    fn a_preprod_kiosk_with_15_minutes_saved_is_held_to_30_on_prod() {
        let mut k = kiosk(Some(NOW - 20 * MIN), true, None);
        k.offline_alert.after_secs = Some(15 * MIN);
        k.client_info.as_mut().unwrap().env = Some("preprod".into());
        assert!(matches!(decide(&k, NOW), Decision::Offline { .. }));
        k.client_info.as_mut().unwrap().env = Some("prod".into());
        assert_eq!(decide(&k, NOW), Decision::Healthy);
    }

    #[test]
    fn each_outage_is_alerted_once_and_its_end_once() {
        let alerted = NOW - 40 * MIN;
        assert_eq!(
            decide(&kiosk(Some(alerted), true, Some(alerted)), NOW),
            Decision::StillOffline
        );
        assert_eq!(
            decide(&kiosk(Some(NOW - MIN), true, Some(alerted)), NOW),
            Decision::BackOnline {
                alerted,
                last_contact: NOW - MIN
            }
        );
        // Alerts turned off meanwhile: forgotten without an email.
        assert_eq!(
            decide(&kiosk(Some(NOW - MIN), false, Some(alerted)), NOW),
            Decision::ClearSilently { alerted }
        );
        assert_eq!(
            decide(&kiosk(Some(alerted), false, Some(alerted)), NOW),
            Decision::StillOffline
        );
    }

    #[test]
    fn kiosks_that_cannot_be_offline_are_ignored() {
        let old = Some(NOW - 86_400);
        let mut never_seen = kiosk(None, true, None);
        never_seen.last_contact = None;
        let mut deleted = kiosk(old, true, None);
        deleted.active = false;
        let mut released = kiosk(old, true, None);
        released.key_released_at = Some(1);
        let mut retired = kiosk(old, true, None);
        retired.retired_at = Some(1);
        let mut no_key = kiosk(old, true, None);
        no_key.key_fingerprint = None;
        for k in [never_seen, deleted, released, retired, no_key] {
            assert_eq!(decide(&k, NOW), Decision::Ignore, "{k:?}");
        }
    }

    #[test]
    fn everything_quiet_at_once_is_ours_not_theirs() {
        let quiet: Vec<Session> = (0..GLOBAL_MIN_KIOSKS)
            .map(|i| kiosk(Some(NOW - 31 * MIN - i as u64), false, None))
            .collect();
        assert_eq!(
            global_quiet(&quiet, NOW),
            Some((NOW - 31 * MIN, GLOBAL_MIN_KIOSKS))
        );

        // One kiosk anywhere checking in recently is enough.
        let mut one_alive = quiet.clone();
        one_alive[0].last_contact = Some(NOW - MIN);
        assert_eq!(global_quiet(&one_alive, NOW), None);

        // Too few kiosks to judge by.
        assert_eq!(global_quiet(&quiet[..GLOBAL_MIN_KIOSKS - 1], NOW), None);
    }

    #[test]
    fn describes_durations() {
        assert_eq!(describe_duration(45 * MIN), "45 minutes");
        assert_eq!(describe_duration(3600), "1 hour");
        assert_eq!(describe_duration(3 * 3600 + 5 * MIN), "3 hours 5 minutes");
        assert_eq!(describe_duration(2 * 86_400 + 4 * 3600), "2 days 4 hours");
    }

    #[test]
    fn the_offline_email_names_the_kiosk_unit_and_when_it_was_seen() {
        let email = offline_email(
            "Front desk",
            "Unit A",
            NOW - 45 * MIN,
            NOW,
            "https://x/admin/sessions/k1",
        );
        assert_eq!(email.subject, "Kiosk offline: Front desk at Unit A");
        assert!(email.body.contains("(45 minutes ago)"), "{}", email.body);
        assert!(email.body.contains("https://x/admin/sessions/k1"));
    }
}

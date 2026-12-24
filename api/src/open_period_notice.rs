//! Automated "you forgot to sign out" emails.
//!
//! Sweeps for periods that are still open (a `start_time` with no `end_time`) and
//! emails the member the same self-service edit link an admin's Remind sends, so they
//! can enter their own finish time. Three waves, at 12h, 24h and 48h after the period
//! started; a period is abandoned once it is a week old.
//!
//! A period is covered when the unit it is **at** has sign-out reminders on
//! (`Location.sign_out_reminders_enabled`, off by default, a super user's tick box on
//! the location form), whichever unit the member belongs to. With no unit on, a run
//! reads the locations and stops. A member who turned these emails off on their
//! settings page (`Person.signed_in_reminders_off_at`) is never mailed.
//!
//! Two properties are load-bearing and worth stating up front:
//!
//! * **The wave machine tolerates slippage.** The next threshold is indexed by how many
//!   waves a period has already had, not by elapsed time, so a wave postponed by quiet
//!   hours, the person gap or a truncated run simply happens on a later run instead of
//!   doubling up. That is what makes truncation and per-location failure isolation safe.
//! * **The unit of politeness is the person, not the period.** One failed kiosk can
//!   leave a member with several open entries; per-period gating would mail them about
//!   each one in a single run.
//!
//! Structured like [`crate::badge_congrats`]: `run` takes an injected `db::Handler` and
//! `mail::Handler`, driven by [`NoticeJob`]: the `open-period-notice` CLI (a dry run
//! unless `--apply`) and the `seslogin-open-period-notice` Lambda, fired hourly by
//! EventBridge Scheduler.

use anyhow::{Result, bail};
use async_graphql::futures_util::stream::{self, StreamExt};
use chrono::Timelike;
use chrono_tz::Australia::Sydney;
use std::collections::HashMap;
use tracing::{error, info, warn};

use crate::db::{self, ListPeriodsPage};
use crate::job::{Job, JobContext, Runner};
use crate::{clock, mail, member_settings, period_email, period_link};

/// Age at which each successive wave becomes due.
pub const WAVE_THRESHOLDS_S: [u64; 3] = [12 * 3600, 24 * 3600, 48 * 3600];

/// A period first seen older than this never enters the funnel at all.
///
/// This is the switch-on safety valve: when a unit turns reminders on, only entries that
/// crossed 12h in roughly the last day get mailed, rather than its entire backlog. It is
/// also more useful: nobody acts on an email about last Tuesday.
const WAVE1_ENTRY_MAX_S: u64 = 36 * 3600;

/// Oldest period the job will consider at all.
pub const MAX_PERIOD_AGE_S: u64 = 7 * 24 * 3600;

/// Minimum gap between two of these emails to the same person, an admin's Remind about
/// one of the entries included.
const MIN_PERSON_GAP_S: u64 = 12 * 3600;

/// Sydney local hours during which sending is permitted.
///
/// The schedule already runs 07:30–20:30, so this only catches a manual invocation, a
/// retry, or someone editing the cron, but an automated mailer that can wake people at
/// 3am deserves a second lock.
const QUIET_HOURS_START_H: u32 = 21;
const QUIET_HOURS_END_H: u32 = 7;

/// How many per-location queries run at once. Enough to hide DynamoDB's tail latency
/// across a few hundred locations without competing with the live API for throughput.
const SWEEP_CONCURRENCY: usize = 8;

/// Page size for the per-location open-period query.
const PERIOD_PAGE_LIMIT: i32 = 500;

/// Which units a run covers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoticeScope {
    /// Every enabled unit with sign-out reminders on. The only scope that may send.
    TurnedOn,
    /// Just these units, whether or not they have reminders on, to see what turning them
    /// on would send. Dry run only.
    Preview(Vec<String>),
    /// Every enabled unit, likewise. Dry run only.
    PreviewAll,
}

pub struct NoticeArgs {
    pub scope: NoticeScope,
    /// Only consider this member's entries.
    pub person_id_filter: Option<String>,
    /// Emails one run may send; the rest wait for the next run.
    pub max_per_run: usize,
    /// Open periods over which a run refuses to send anything.
    pub max_candidates: usize,
    pub dry_run: bool,
    pub now: u64,
    pub override_to: Option<String>,
}

impl NoticeArgs {
    /// What the scheduled run does, with the caps from the environment if set.
    pub fn from_env(now: u64, dry_run: bool) -> Self {
        Self {
            scope: NoticeScope::TurnedOn,
            person_id_filter: None,
            max_per_run: parse_env_usize("OPEN_PERIOD_NOTICE_MAX_PER_RUN").unwrap_or(200),
            max_candidates: parse_env_usize("OPEN_PERIOD_NOTICE_MAX_CANDIDATES").unwrap_or(2000),
            dry_run,
            now,
            override_to: None,
        }
    }
}

fn parse_env_usize(key: &str) -> Option<usize> {
    std::env::var(key).ok().and_then(|v| v.trim().parse().ok())
}

/// The open-period notices, as a [`Job`]: `seslogin-open-period-notice`, scheduled
/// hourly 07:30–20:30 Sydney, and the `open-period-notice` CLI.
///
/// Covers the locations with sign-out reminders turned on. The SNS alert for a run
/// that refused to send is only ever sent by the Lambda, so a run by hand can never
/// page anyone.
pub struct NoticeJob;

#[derive(clap::Args)]
pub struct NoticeJobArgs {
    /// Only consider this member's entries (person ID).
    #[arg(long)]
    pub person_id: Option<String>,

    /// Preview this location whether or not it has sign-out reminders turned on.
    /// Repeatable. Dry run only.
    #[arg(long = "location-id", conflicts_with = "apply")]
    pub location_ids: Vec<String>,

    /// Preview every enabled location: how many emails would turning it on everywhere
    /// send? Dry run only.
    #[arg(long, conflicts_with_all = ["apply", "location_ids"])]
    pub all_locations: bool,

    /// Evaluate as though it were this Unix timestamp, e.g. to preview a later wave or
    /// to run at night. Dry run only: the send markers must carry real times.
    #[arg(long, conflicts_with = "apply")]
    pub now: Option<u64>,

    /// Send every email to this address instead of the member's.
    #[arg(long)]
    pub override_to: Option<String>,
}

impl Job for NoticeJob {
    const NAME: &'static str = "open-period-notice";
    const ABOUT: &'static str =
        "Run the open-period (\"you forgot to sign out\") notice job manually";
    const APPLY_HELP: &'static str = "Send the emails. Without it this is a dry run, which \
        prints the email content to stdout instead of sending it, and records nothing";
    type Args = NoticeJobArgs;
    type Output = NoticeStats;

    fn lambda_args(_event: &serde_json::Value) -> Result<NoticeJobArgs> {
        Ok(NoticeJobArgs {
            person_id: None,
            location_ids: Vec::new(),
            all_locations: false,
            now: None,
            override_to: None,
        })
    }

    fn lambda_response(stats: &NoticeStats) -> serde_json::Value {
        serde_json::json!({
            "ok": !stats.refused,
            "sent": stats.sent_total(),
            "candidates": stats.candidates,
            "refused": stats.refused,
        })
    }

    async fn run(ctx: &JobContext, args: NoticeJobArgs) -> Result<NoticeStats> {
        // Writable when applying: issuing an edit-link token and stamping the notice
        // markers are both writes to `ephemeral_state`.
        let db = ctx.dynamodb().await?;
        let mailer = crate::sesmail::Mailer::new().await;
        let mut notice = NoticeArgs::from_env(
            args.now.unwrap_or_else(clock::now_sec),
            ctx.mode.is_dry_run(),
        );
        notice.person_id_filter = args.person_id;
        notice.override_to = args.override_to;
        if args.all_locations {
            notice.scope = NoticeScope::PreviewAll;
        } else if !args.location_ids.is_empty() {
            notice.scope = NoticeScope::Preview(args.location_ids);
        }

        let started = std::time::Instant::now();
        let stats = run(&db, &mailer, &notice).await?;
        log_stats(&stats, started.elapsed().as_millis());

        // The circuit breaker only trips when the org-wide picture looks broken
        // (kiosks not signing anyone out), which no amount of log-reading will
        // surface on its own.
        if stats.refused && ctx.runner == Runner::Lambda {
            alert_refused(&stats).await?;
        }

        // Fail the run, so the alarm on the Lambda's errors fires. The async retry it
        // causes is safe: anyone already mailed, or whose send failed, is inside their
        // gap.
        if stats.failures() > 0 {
            bail!(
                "{} location(s) could not be read and {} member(s) could not be emailed",
                stats.location_query_failures,
                stats.send_failures,
            );
        }
        Ok(stats)
    }
}

async fn alert_refused(stats: &NoticeStats) -> Result<()> {
    let Ok(topic_arn) = std::env::var("SNS_TOPIC_ARN") else {
        warn!("SNS_TOPIC_ARN not set, cannot alert on the refused run");
        return Ok(());
    };
    let message = format!(
        "The open-period notice job found {} open periods, over its safety limit, \
         and sent nothing.\n\n\
         That many members still signed in usually means kiosks have stopped \
         signing people out rather than a genuine backlog. Check recent periods \
         for the affected locations before raising the limit.",
        stats.candidates,
    );
    crate::job::publish_sns(
        &topic_arn,
        "seslogin: open-period notice refused to send",
        &message,
    )
    .await
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct NoticeStats {
    pub locations_queried: usize,
    pub location_query_failures: usize,
    pub candidates: usize,
    pub persons: usize,
    pub skipped_gap: usize,
    pub skipped_guest: usize,
    pub skipped_no_email: usize,
    pub skipped_opted_out: usize,
    pub skipped_deleted: usize,
    pub skipped_not_due: usize,
    pub skipped_too_old_to_enter: usize,
    /// Finished, deleted or changed between the sweep and the send.
    pub skipped_changed: usize,
    pub sent_wave: [usize; WAVE_THRESHOLDS_S.len()],
    pub send_failures: usize,
    /// People left unevaluated because the per-run cap was reached. An upper bound on
    /// withheld emails, not a count of them: some would have had nothing due. They are
    /// picked up on a later run.
    pub truncated: usize,
    pub refused: bool,
}

impl NoticeStats {
    pub fn sent_total(&self) -> usize {
        self.sent_wave.iter().sum()
    }

    /// Units or members the run could not deal with.
    pub fn failures(&self) -> usize {
        self.location_query_failures + self.send_failures
    }
}

/// One structured line per run. At a few hundred locations nobody reads the narrative
/// log, so everything worth alerting on has to be a field here.
pub fn log_stats(stats: &NoticeStats, duration_ms: u128) {
    info!(
        log_type = "open_period_notice",
        locations_queried = stats.locations_queried,
        location_query_failures = stats.location_query_failures,
        candidates = stats.candidates,
        persons = stats.persons,
        skipped_gap = stats.skipped_gap,
        skipped_guest = stats.skipped_guest,
        skipped_no_email = stats.skipped_no_email,
        skipped_opted_out = stats.skipped_opted_out,
        skipped_deleted = stats.skipped_deleted,
        skipped_not_due = stats.skipped_not_due,
        skipped_too_old_to_enter = stats.skipped_too_old_to_enter,
        skipped_changed = stats.skipped_changed,
        sent_wave1 = stats.sent_wave[0],
        sent_wave2 = stats.sent_wave[1],
        sent_wave3 = stats.sent_wave[2],
        sent_total = stats.sent_total(),
        send_failures = stats.send_failures,
        truncated = stats.truncated,
        refused = stats.refused,
        duration_ms = duration_ms,
        "open-period notice run complete"
    );
}

// ── Pure helpers ────────────────────────────────────────────────────────────

/// The `start_time` band covering every wave: old enough for wave 1, young
/// enough that we still care.
pub fn selection_window(now: u64) -> (u64, u64) {
    (
        now.saturating_sub(MAX_PERIOD_AGE_S),
        now.saturating_sub(WAVE_THRESHOLDS_S[0]),
    )
}

/// Is `now` inside the hours this job may send email?
pub fn within_sending_hours(now: u64) -> bool {
    let hour = chrono::DateTime::from_timestamp(now as i64, 0)
        .unwrap_or_default()
        .with_timezone(&Sydney)
        .hour();
    (QUIET_HOURS_END_H..QUIET_HOURS_START_H).contains(&hour)
}

/// Why a period is or isn't due for its next wave.
#[derive(Debug, PartialEq, Eq)]
pub enum WaveDecision {
    /// Send wave number `index` (0-based).
    Due { index: usize },
    /// Not yet old enough for the next wave, or past the 7-day cap.
    NotDue,
    /// Never notified, and already too old to start.
    TooOldToEnter,
}

/// Decide whether `start_time` is due for its next wave at `now`.
///
/// Person-level gating is applied separately by the caller — this is purely
/// about the period's own age and history.
pub fn wave_decision(start_time: u64, sent_count: usize, now: u64) -> WaveDecision {
    let age = now.saturating_sub(start_time);
    if age > MAX_PERIOD_AGE_S || sent_count >= WAVE_THRESHOLDS_S.len() {
        return WaveDecision::NotDue;
    }
    if age < WAVE_THRESHOLDS_S[sent_count] {
        return WaveDecision::NotDue;
    }
    // Only entry into the funnel is age-capped; once a period has had a wave it
    // keeps its remaining ones even if later waves land well past the cap.
    if sent_count == 0 && age >= WAVE1_ENTRY_MAX_S {
        return WaveDecision::TooOldToEnter;
    }
    WaveDecision::Due { index: sent_count }
}

/// Pick which of a person's open periods to email about: the oldest one that is
/// due. Returns its index in `periods` alongside the wave to send.
///
/// Only one is ever chosen — the remainder wait for the person's next window.
pub fn pick_period_for_person(
    periods: &[(&db::Period, usize)],
    now: u64,
) -> Option<(usize, usize)> {
    periods
        .iter()
        .enumerate()
        .filter_map(|(i, (period, sent_count))| {
            match wave_decision(period.start_time, *sent_count, now) {
                WaveDecision::Due { index } => Some((i, index, period.start_time)),
                _ => None,
            }
        })
        .min_by_key(|(_, _, start_time)| *start_time)
        .map(|(i, index, _)| (i, index))
}

// ── The job ─────────────────────────────────────────────────────────────────

pub async fn run(
    db: &impl db::Handler,
    mailer: &impl mail::Handler,
    args: &NoticeArgs,
) -> Result<NoticeStats> {
    if args.scope != NoticeScope::TurnedOn && !args.dry_run {
        bail!("a preview of units without sign-out reminders on can only be a dry run");
    }
    let mut stats = NoticeStats::default();

    // Applies to dry runs too, so a preview is an honest simulation of what the
    // scheduled run would do. To preview outside these hours, pass `--now` with a
    // daytime timestamp.
    if !within_sending_hours(args.now) {
        info!("open-period notice: outside sending hours in Sydney, skipping this run");
        return Ok(stats);
    }

    let locations = covered_locations(db, &args.scope).await?;
    if locations.is_empty() {
        info!("open-period notice: no unit has sign-out reminders on");
        return Ok(stats);
    }

    let (lo, hi) = selection_window(args.now);
    let mut candidates = sweep_locations(db, &locations, lo, hi, &mut stats).await;
    if let Some(person_id) = &args.person_id_filter {
        candidates.retain(|p| p.person_id.as_ref() == Some(person_id));
    }
    stats.candidates = candidates.len();

    if candidates.len() > args.max_candidates {
        // Far more open periods than healthy units produce. That is a signal something
        // is broken (kiosks not signing anyone out), not a backlog to work through, so
        // refuse rather than mail hundreds of people about it.
        error!(
            candidates = candidates.len(),
            max_candidates = args.max_candidates,
            "open-period notice: candidate count over the circuit breaker, refusing to send"
        );
        stats.refused = true;
        return Ok(stats);
    }

    let by_person = group_by_person(db, candidates, &mut stats).await?;
    stats.persons = by_person.len();

    send_all(db, mailer, args, &locations, by_person, &mut stats).await;
    Ok(stats)
}

/// The units this run covers: id to name.
async fn covered_locations(
    db: &impl db::Handler,
    scope: &NoticeScope,
) -> Result<HashMap<String, String>> {
    let locations = db
        .list_locations(db::ListLocationsFilter::EnabledOnly)
        .await?;
    if let NoticeScope::Preview(ids) = scope
        && let Some(missing) = ids
            .iter()
            .find(|id| !locations.iter().any(|l| l.id == **id))
    {
        bail!("no enabled location has ID {missing}");
    }
    Ok(locations
        .into_iter()
        .filter(|l| match scope {
            NoticeScope::TurnedOn => l.sign_out_reminders_enabled,
            NoticeScope::Preview(ids) => ids.contains(&l.id),
            NoticeScope::PreviewAll => true,
        })
        .map(|l| (l.id, l.name))
        .collect())
}

/// Query every location's open periods with bounded concurrency.
///
/// A failing location is logged and counted, never fatal here: one bad unit must not
/// cost every other unit its run. The wave machine picks those periods up on a later run.
async fn sweep_locations(
    db: &impl db::Handler,
    locations: &HashMap<String, String>,
    lo: u64,
    hi: u64,
    stats: &mut NoticeStats,
) -> Vec<db::Period> {
    let mut out = Vec::new();
    // Owned ids, not `&String`s: a closure over borrowed items makes this future's
    // `Send` bound depend on a higher-ranked lifetime rustc can't prove, which the
    // job runner needs.
    let mut queries = stream::iter(locations.keys().cloned())
        .map(|location_id| async move {
            let result = open_periods_for_location(db, &location_id, lo, hi).await;
            (location_id, result)
        })
        .buffer_unordered(SWEEP_CONCURRENCY);
    while let Some((location_id, result)) = queries.next().await {
        stats.locations_queried += 1;
        match result {
            Ok(periods) => out.extend(periods),
            Err(e) => {
                stats.location_query_failures += 1;
                warn!("open-period notice: listing periods for {location_id} failed: {e:#}");
            }
        }
    }
    out
}

/// All open periods for one location whose `start_time` is inside the band.
///
/// Hits the sparse `location_open-start_time-index`, which contains only open,
/// non-deleted periods — no filter expression, no wasted reads.
async fn open_periods_for_location(
    db: &impl db::Handler,
    location_id: &str,
    lo: u64,
    hi: u64,
) -> Result<Vec<db::Period>> {
    let mut all = Vec::new();
    let mut after: Option<db::PeriodCursor> = None;
    loop {
        let page = ListPeriodsPage {
            after: after.clone(),
            before: None,
            limit: PERIOD_PAGE_LIMIT,
            descending: false,
        };
        let batch = db
            .list_periods_for_location(location_id, true, Some((lo, hi)), None, page)
            .await?;
        let done = batch.len() < PERIOD_PAGE_LIMIT as usize;
        if let Some(last) = batch.last() {
            after = Some(db::PeriodCursor {
                id: last.id.clone(),
                start_time: last.start_time,
            });
        }
        all.extend(batch);
        if done {
            break;
        }
    }
    Ok(all)
}

/// A person, their email, and the open periods we might write to them about.
struct PersonGroup {
    person: db::Person,
    email: String,
    periods: Vec<db::Period>,
}

/// Resolve people, drop the ones we can't or shouldn't email, and group.
async fn group_by_person(
    db: &impl db::Handler,
    candidates: Vec<db::Period>,
    stats: &mut NoticeStats,
) -> Result<Vec<PersonGroup>> {
    let mut by_person: HashMap<String, Vec<db::Period>> = HashMap::new();
    for period in candidates {
        match &period.person_id {
            Some(person_id) => by_person.entry(person_id.clone()).or_default().push(period),
            // Guest sign-ins have no member record and so no address.
            None => stats.skipped_guest += 1,
        }
    }

    let person_ids: Vec<String> = by_person.keys().cloned().collect();
    if person_ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut people: HashMap<String, db::Person> = db
        .get_persons(&person_ids)
        .await?
        .into_iter()
        .flatten()
        .filter(|p| p.deleted.is_none())
        .map(|p| (p.id.clone(), p))
        .collect();

    let mut groups = Vec::new();
    for (person_id, periods) in by_person {
        let Some(person) = people.remove(&person_id) else {
            stats.skipped_deleted += periods.len();
            continue;
        };
        if person.signed_in_reminders_off_at.is_some() {
            stats.skipped_opted_out += periods.len();
            continue;
        }
        let email = person
            .email
            .as_deref()
            .map(str::trim)
            .unwrap_or_default()
            .to_string();
        if email.is_empty() {
            stats.skipped_no_email += periods.len();
            continue;
        }
        groups.push(PersonGroup {
            person,
            email,
            periods,
        });
    }
    Ok(groups)
}

/// Apply the person gap and wave state, then send at most one email per person.
async fn send_all(
    db: &impl db::Handler,
    mailer: &impl mail::Handler,
    args: &NoticeArgs,
    locations: &HashMap<String, String>,
    mut groups: Vec<PersonGroup>,
    stats: &mut NoticeStats,
) {
    // Oldest-first so a truncated run works through the longest-open entries, and a
    // truncated tail ages into the front of the queue rather than starving.
    groups.sort_by_key(|g| {
        g.periods
            .iter()
            .map(|p| p.start_time)
            .min()
            .unwrap_or(u64::MAX)
    });

    for group in groups {
        if stats.sent_total() + stats.send_failures >= args.max_per_run {
            stats.truncated += 1;
            continue;
        }
        if let Err(e) = send_for_person(db, mailer, args, locations, &group, stats).await {
            stats.send_failures += 1;
            warn!(
                "open-period notice: failed for person {}: {e:#}",
                group.person.id
            );
        }
    }

    if stats.truncated > 0 {
        info!(
            truncated = stats.truncated,
            max_per_run = args.max_per_run,
            "open-period notice: hit the per-run cap; the rest will be picked up next run"
        );
    }
}

async fn send_for_person(
    db: &impl db::Handler,
    mailer: &impl mail::Handler,
    args: &NoticeArgs,
    locations: &HashMap<String, String>,
    group: &PersonGroup,
    stats: &mut NoticeStats,
) -> Result<()> {
    let person_id = group.person.id.as_str();
    let within_gap = |sent_at: u64| args.now.saturating_sub(sent_at) < MIN_PERSON_GAP_S;

    // Cheapest check first: a gap-blocked person costs one read and no per-period
    // lookups.
    if period_link::notice_person_last_sent(db, person_id, args.now)
        .await?
        .is_some_and(within_gap)
    {
        stats.skipped_gap += 1;
        return Ok(());
    }

    let mut with_counts = Vec::with_capacity(group.periods.len());
    for period in &group.periods {
        let sent_count = period_link::notice_period_sent_count(db, &period.id).await?;
        with_counts.push((period, sent_count));
    }

    let Some((idx, wave)) = pick_period_for_person(&with_counts, args.now) else {
        // Nothing due. Split the reason out so the stat line distinguishes "not yet"
        // from "we will never nag about this one".
        for (period, sent_count) in &with_counts {
            match wave_decision(period.start_time, *sent_count, args.now) {
                WaveDecision::TooOldToEnter => stats.skipped_too_old_to_enter += 1,
                _ => stats.skipped_not_due += 1,
            }
        }
        return Ok(());
    };
    let period = with_counts[idx].0;

    // An admin's Remind about any of these entries counts towards the gap too.
    for candidate in &group.periods {
        if period_link::reminder_last_sent(db, &candidate.id)
            .await?
            .is_some_and(within_gap)
        {
            stats.skipped_gap += 1;
            return Ok(());
        }
    }

    // The sweep read an index some time ago; they may have signed out since.
    let current = db
        .get_periods(&[&period.id])
        .await?
        .into_iter()
        .next()
        .flatten();
    let Some(period) = current.filter(|p| {
        p.end_time.is_none()
            && p.deleted.is_none()
            && p.start_time == period.start_time
            && p.person_id.as_deref() == Some(person_id)
    }) else {
        stats.skipped_changed += 1;
        return Ok(());
    };

    let location_name = locations
        .get(&period.location_id)
        .map_or("your unit", String::as_str);
    let category = match &period.category_id {
        Some(category_id) => db
            .get_categories(&[category_id])
            .await?
            .into_iter()
            .flatten()
            .next(),
        None => None,
    };

    let to = args.override_to.as_deref().unwrap_or(&group.email);
    let subject = period_email::subject(None);
    let body = |url: &str, settings_url: &str| {
        period_email::build(&period_email::PeriodEmail {
            first_name: &group.person.first_name,
            location_name,
            category_name: category.as_ref().map(|c| c.name.as_str()),
            start_time: period.start_time,
            end_time: None,
            url,
            settings_url,
        })
    };

    if args.dry_run {
        // No token is issued on a dry run, so the links are placeholders.
        println!(
            "--- DRY RUN: would send wave {} to {to} about period {} ---",
            wave + 1,
            period.id,
        );
        println!("Subject: {subject}");
        println!("{}", body("<edit link>", "<settings link>"));
        println!("--- END ---");
        stats.sent_wave[wave] += 1;
        return Ok(());
    }

    // Stamp the person gap *before* sending: if the send then fails, this person waits
    // their window rather than being retried every run.
    period_link::record_notice_person_sent(db, person_id, args.now).await?;

    let token = period_link::issue_period_link_token(db, &period.id).await?;
    let settings_token =
        member_settings::issue_token(db, person_id, member_settings::LINK_LIFETIME_S).await?;
    let body = body(
        &period_link::edit_link_url(&token),
        &member_settings::settings_url(&settings_token, &group.email),
    );

    info!(
        period_id = %period.id,
        person_id,
        wave = wave + 1,
        "open-period notice: sending"
    );
    mailer
        .send_plain_text(crate::mail::EmailKind::SignOutReminder, to, subject, &body)
        .await?;
    stats.sent_wave[wave] += 1;

    // Bump the wave counter *after* a successful send, so a transient SES failure
    // retries this wave rather than silently consuming it. The email has already gone,
    // so a failure here must not propagate: worst case is one duplicate a window later,
    // which the person gap bounds.
    if let Err(e) = period_link::record_notice_period_sent(db, &period.id, wave + 1, args.now).await
    {
        warn!(
            "open-period notice: failed to record wave {} for period {}: {e:#}",
            wave + 1,
            period.id
        );
    }
    // Starts Remind's cooldown, so an admin can't send the same email straight after.
    if let Err(e) = period_link::record_reminder_sent(db, &period.id, args.now).await {
        warn!(
            "open-period notice: failed to record admin cooldown for period {}: {e:#}",
            period.id
        );
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: u64 = 3600;

    fn period(id: &str, start_time: u64) -> db::Period {
        db::Period {
            id: id.to_string(),
            person_id: Some("person-1".to_string()),
            guest_name: None,
            comment: None,
            location_id: "loc-1".to_string(),
            category_id: None,
            start_time,
            end_time: None,
            signed_in_session_id: None,
            signed_out_session_id: None,
            version: 0,
            nitc_event_id: None,
            nitc_participant_id: None,
            nitc_exported_version: None,
            deleted: None,
            created_at: None,
            updated_at: None,
        }
    }

    #[test]
    fn selection_window_spans_wave_one_to_the_age_cap() {
        let now = 10 * 24 * H;
        let (lo, hi) = selection_window(now);
        assert_eq!(hi, now - 12 * H, "youngest candidate is wave-1 age");
        assert_eq!(lo, now - 7 * 24 * H, "oldest candidate is the 7-day cap");
    }

    #[test]
    fn wave_one_fires_at_twelve_hours_not_before() {
        let start = 1_717_196_400;
        assert_eq!(
            wave_decision(start, 0, start + 11 * H),
            WaveDecision::NotDue
        );
        assert_eq!(
            wave_decision(start, 0, start + 12 * H),
            WaveDecision::Due { index: 0 }
        );
    }

    #[test]
    fn each_wave_waits_for_its_own_threshold() {
        let start = 1_717_196_400;
        // Wave 2 is due at 24h, not at 12h+something.
        assert_eq!(
            wave_decision(start, 1, start + 23 * H),
            WaveDecision::NotDue
        );
        assert_eq!(
            wave_decision(start, 1, start + 24 * H),
            WaveDecision::Due { index: 1 }
        );
        // Wave 3 at 48h.
        assert_eq!(
            wave_decision(start, 2, start + 47 * H),
            WaveDecision::NotDue
        );
        assert_eq!(
            wave_decision(start, 2, start + 48 * H),
            WaveDecision::Due { index: 2 }
        );
    }

    #[test]
    fn three_waves_then_silence() {
        let start = 1_717_196_400;
        assert_eq!(
            wave_decision(start, 3, start + 5 * 24 * H),
            WaveDecision::NotDue
        );
    }

    #[test]
    fn nothing_is_sent_past_the_seven_day_cap() {
        let start = 1_717_196_400;
        assert_eq!(
            wave_decision(start, 1, start + 7 * 24 * H + 1),
            WaveDecision::NotDue
        );
    }

    #[test]
    fn a_period_too_old_on_first_sight_never_enters_the_funnel() {
        let start = 1_717_196_400;
        // This is the switch-on protection: a five-day-old entry that has never
        // been notified is left alone entirely...
        assert_eq!(
            wave_decision(start, 0, start + 5 * 24 * H),
            WaveDecision::TooOldToEnter
        );
        // ...but one already in the funnel keeps its remaining waves.
        assert_eq!(
            wave_decision(start, 1, start + 5 * 24 * H),
            WaveDecision::Due { index: 1 }
        );
    }

    #[test]
    fn entry_window_boundary() {
        let start = 1_717_196_400;
        assert_eq!(
            wave_decision(start, 0, start + 36 * H - 1),
            WaveDecision::Due { index: 0 }
        );
        assert_eq!(
            wave_decision(start, 0, start + 36 * H),
            WaveDecision::TooOldToEnter
        );
    }

    #[test]
    fn a_backwards_clock_does_not_underflow() {
        let start = 1_000_000;
        assert_eq!(wave_decision(start, 0, start - 5000), WaveDecision::NotDue);
    }

    #[test]
    fn oldest_due_period_is_chosen() {
        let now = 1_717_196_400 + 30 * 24 * H;
        let older = period("older", now - 40 * H);
        let newer = period("newer", now - 13 * H);
        // `older` is past the entry window at sent_count 0, so with both fresh
        // only `newer` is eligible.
        let fresh = vec![(&older, 0usize), (&newer, 0usize)];
        assert_eq!(pick_period_for_person(&fresh, now), Some((1, 0)));

        // Once `older` is in the funnel it wins, being the longest open.
        let mixed = vec![(&older, 1usize), (&newer, 0usize)];
        assert_eq!(pick_period_for_person(&mixed, now), Some((0, 1)));
    }

    #[test]
    fn nothing_due_yields_none() {
        let now = 1_717_196_400 + 30 * 24 * H;
        let fresh = period("fresh", now - 2 * H);
        assert_eq!(pick_period_for_person(&[(&fresh, 0)], now), None);
    }

    #[test]
    fn only_one_period_is_ever_picked() {
        let now = 1_717_196_400 + 30 * 24 * H;
        let a = period("a", now - 13 * H);
        let b = period("b", now - 14 * H);
        let c = period("c", now - 15 * H);
        let all = vec![(&a, 0usize), (&b, 0usize), (&c, 0usize)];
        // Three due, one chosen — the oldest.
        assert_eq!(pick_period_for_person(&all, now), Some((2, 0)));
    }

    /// 2024-06-01 is winter (AEST, UTC+10); 2024-12-01 is summer (AEDT, UTC+11).
    fn sydney_ts(y: i32, m: u32, d: u32, h: u32, min: u32) -> u64 {
        use chrono::TimeZone;
        Sydney
            .with_ymd_and_hms(y, m, d, h, min, 0)
            .unwrap()
            .timestamp() as u64
    }

    #[test]
    fn sending_hours_bracket_the_schedule() {
        // The schedule runs 07:30–20:30; the guard must admit both ends.
        assert!(within_sending_hours(sydney_ts(2024, 6, 1, 7, 30)));
        assert!(within_sending_hours(sydney_ts(2024, 6, 1, 20, 30)));
        // And exclude the night either side.
        assert!(!within_sending_hours(sydney_ts(2024, 6, 1, 6, 59)));
        assert!(!within_sending_hours(sydney_ts(2024, 6, 1, 21, 0)));
        assert!(!within_sending_hours(sydney_ts(2024, 6, 1, 2, 0)));
    }

    #[test]
    fn sending_hours_follow_sydney_across_dst() {
        // Same wall-clock times in summer must behave identically — the guard is
        // about when a member's phone buzzes, not about UTC.
        assert!(within_sending_hours(sydney_ts(2024, 12, 1, 7, 30)));
        assert!(within_sending_hours(sydney_ts(2024, 12, 1, 20, 30)));
        assert!(!within_sending_hours(sydney_ts(2024, 12, 1, 21, 0)));
        assert!(!within_sending_hours(sydney_ts(2024, 12, 1, 3, 0)));
    }

    #[test]
    fn every_scheduled_run_falls_inside_sending_hours() {
        // The cron is `cron(30 7-20 * * ? *)` in Sydney. If someone widens that
        // range without widening the guard, the extra runs would silently do
        // nothing — so pin the two together here.
        for hour in 7..=20 {
            assert!(
                within_sending_hours(sydney_ts(2024, 6, 1, hour, 30)),
                "scheduled run at {hour}:30 would be blocked by the guard"
            );
        }
    }

    #[test]
    fn stats_total_sums_the_waves() {
        let mut stats = NoticeStats {
            sent_wave: [2, 1, 4],
            ..Default::default()
        };
        assert_eq!(stats.sent_total(), 7);
        stats.sent_wave[0] += 1;
        assert_eq!(stats.sent_total(), 8);
    }
}

//! seslogin `cli` — a thin, ergonomic wrapper over the DB API.
//!
//! Each object type is a subcommand. `get <ids…>` shows one attribute per line
//! (with referenced IDs decoded to names in parens); `list` renders a table with
//! the ID in the first column. Commands that write do so straight away; pass the
//! global `--dry-run` to have them report what they would change instead.

use anyhow::{Result, anyhow};
use chrono::{DateTime, Local, NaiveDate};
use clap::{Parser, Subcommand};
use seslogin::audit::{self, AuditContext, AuditingHandler};
use seslogin::badges;
use seslogin::db::{
    self, ApiToken, Category, CategoryDisplay, CategoryStore, Handler, KioskKeyStore,
    ListApiTokensFilter, ListLocationsFilter, ListPeriodsPage, ListSessionsQuery, Location,
    LocationStore, NitcEvent, NitcGroup, NitcGroupStore, Period, PeriodCursor, PeriodStore, Person,
    PersonStore, PersonUpdateShape, ScanCursor, Session, SessionStore, SessionUpdateShape, User,
};
use seslogin::dynamodb;
use seslogin::request_metrics::{self, RequestMetrics};
use seslogin::ses_api;
use seslogin::text_table::{DIVIDER, print_detail, print_table};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, Write};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Parser, Debug)]
#[command(about = "Inspector and editor for the seslogin DB API")]
struct Cli {
    /// DynamoDB table prefix (e.g. "seslogin"). Falls back to the DB_PREFIX env var.
    #[arg(long, global = true)]
    db_prefix: Option<String>,

    /// Report what the command would change without writing anything. Only the
    /// write commands (`session set-config-key`, `session edit`, `person clear-badges`,
    /// `period-link issue`) act on it; the inspectors never write either way.
    #[arg(long, global = true, default_value_t = false)]
    dry_run: bool,

    #[command(subcommand)]
    object: Object,
}

#[derive(Subcommand, Debug)]
enum Object {
    /// Members synced from the SES API.
    Person {
        #[command(subcommand)]
        cmd: PersonCmd,
    },
    /// Locations (mapped to SES headquarters).
    Location {
        #[command(subcommand)]
        cmd: LocationCmd,
    },
    /// Kiosk/device sessions.
    Session {
        #[command(subcommand)]
        cmd: SessionCmd,
    },
    /// The `kiosk_key` table: which session each kiosk device key is bound to.
    KioskKey {
        #[command(subcommand)]
        cmd: KioskKeyCmd,
    },
    /// Attendance periods.
    Period {
        #[command(subcommand)]
        cmd: PeriodCmd,
    },
    /// Activity categories.
    Category {
        #[command(subcommand)]
        cmd: CategoryCmd,
    },
    /// System admin users.
    User {
        #[command(subcommand)]
        cmd: UserCmd,
    },
    /// Programmatic API tokens.
    ApiToken {
        #[command(subcommand)]
        cmd: ApiTokenCmd,
    },
    /// NITC topic groups.
    NitcGroup {
        #[command(subcommand)]
        cmd: NitcGroupCmd,
    },
    /// NITC tags.
    NitcTag {
        #[command(subcommand)]
        cmd: NitcTagCmd,
    },
    /// NITC events.
    NitcEvent {
        #[command(subcommand)]
        cmd: NitcEventCmd,
    },
    /// A unit's perpetual trophies.
    Trophy {
        #[command(subcommand)]
        cmd: TrophyCmd,
    },
    /// Daily activity-summary email subscriptions.
    ActivitySummary {
        #[command(subcommand)]
        cmd: ActivitySummaryCmd,
    },
    /// Live reference data from the SES headquarters API: the NITC types and
    /// participant types NITC groups and categories point at by free-text value,
    /// plus the tags backing NITC groups. None of these is mirrored in our DB
    /// (unlike `nitc-tag list`, which reads the local mirror `load-nitc-tags`
    /// populates), so this talks to SES directly. Needs SES_API_BASE_URL /
    /// SES_API_KEY; touches no DB, so DB_PREFIX is not required.
    Ses {
        #[command(subcommand)]
        cmd: SesCmd,
    },
    /// Issue a secure single-period edit-link token. WRITES a hashed record to the
    /// `ephemeral_state` table.
    PeriodLink {
        #[command(subcommand)]
        cmd: PeriodLinkCmd,
    },
    /// Walk a whole table with a base-table scan, reporting rows that fail to hydrate.
    ///
    /// Unlike every other command here this bypasses the indexes, so it reaches rows no
    /// query can: a person with a malformed `location_id`, a soft-deleted period or
    /// session. Scans are expensive — `person` and `period` are the largest tables.
    Scan {
        #[arg(long)]
        table: ScanTableArg,
        /// Items examined per request. Not the number of rows returned.
        #[arg(long, default_value_t = 500)]
        limit: i32,
        /// Stop after this many pages instead of walking the whole table.
        #[arg(long)]
        max_pages: Option<usize>,
    },
    /// Generate new record IDs using the same scheme `db.rs` uses for every
    /// entity (12-char nanoid). Does not touch the DB or reserve/check
    /// anything — just a source of IDs to pass as `--id` to a `create`
    /// command, e.g. to pre-allocate an ID in one DB so it can be reused
    /// verbatim in another.
    Id {
        /// How many IDs to print, one per line.
        #[arg(long, default_value_t = 1)]
        count: usize,
    },
}

#[derive(clap::ValueEnum, Clone, Copy, Debug)]
enum ScanTableArg {
    Person,
    Period,
    Session,
    UserToken,
    NitcEvent,
}

#[derive(Subcommand, Debug)]
enum PeriodLinkCmd {
    /// Issue a link token granting view/edit access to one period. Writes a hashed
    /// record to `ephemeral_state` and prints the raw token (shown only once).
    Issue {
        /// The period ID to grant access to.
        period_id: String,
        /// Print a ready-to-open edit URL against this origin instead of the bare
        /// token, e.g. --base-url http://localhost:5173
        #[arg(long)]
        base_url: Option<String>,
    },
}

#[derive(Subcommand, Debug)]
enum PersonCmd {
    /// Show one or more people by ID.
    Get { ids: Vec<String> },
    /// Look up a person by registration number.
    GetByRego { registration_number: String },
    /// Look up a person by SES API person ID.
    GetBySesId { ses_api_person_id: String },
    /// List people for a location: those whose primary unit it is.
    List {
        #[arg(long)]
        location: String,
        /// Include soft-deleted people.
        #[arg(long)]
        include_deleted: bool,
        /// Also list members of other units who volunteer here (as the admin site's
        /// Members page does), not only those whose primary unit this is.
        #[arg(long)]
        include_secondary: bool,
    },
    /// List members with their most recent period, for spotting manually created
    /// members that are never actually used.
    ///
    /// Every matching member is listed, including those with no activity at all —
    /// a row showing no period is the signal you are looking for. The activity
    /// scan is location-scoped, so periods a member recorded at some *other*
    /// location are not counted; `--last-ever` fills in their true last period
    /// across all locations. Run fleet-wide (no `--location`) this costs a full
    /// period scan per enabled location, the same as `location list-active`.
    ListActive {
        /// Restrict to one location. Defaults to every enabled location.
        #[arg(long)]
        location: Option<String>,
        /// Activity window: only consider periods started within this many days.
        #[arg(long, default_value_t = 90)]
        days: u64,
        /// Only members with no SES API person ID — i.e. created by hand, not by sync.
        #[arg(long)]
        unsynced: bool,
        /// For members with no period in the window, run one extra indexed query
        /// each to find their true most recent period ever (any location). Costs
        /// one query per inactive member.
        #[arg(long)]
        last_ever: bool,
        /// Include soft-deleted members.
        #[arg(long)]
        include_deleted: bool,
        /// Emit RFC 4180 CSV on stdout instead of a table.
        #[arg(long)]
        csv: bool,
    },
    /// Clear the badge state (counters, streaks and awards) of every member of every
    /// location with badges enabled, so they start earning again from nothing. Walks
    /// disabled and soft-deleted rows too, so a member restored later doesn't bring old
    /// badges back. WRITES to the `person` table (not audited: badge state is derived
    /// data) — pass the global `--dry-run` to preview instead.
    ClearBadges {
        /// Restrict to one location, which must have badges enabled.
        #[arg(long)]
        location: Option<String>,
    },
    /// Write `email_key` on every person with an email who lacks it, so Tally sign-in
    /// can find them by email. A one-off backfill for emails set before the key
    /// existed; safe to re-run. Writes unless the global `--dry-run` is given.
    StampEmailKeys,
}

#[derive(Subcommand, Debug)]
enum LocationCmd {
    /// Show one or more locations by ID.
    Get { ids: Vec<String> },
    /// List locations.
    List {
        /// Include disabled locations.
        #[arg(long)]
        all: bool,
    },
    /// List enabled locations with recent activity (periods, distinct members, active sessions).
    ListActive {
        /// Activity window: only consider periods started within this many days.
        #[arg(long, default_value_t = 30)]
        days: u64,
        /// A session counts as "active" if its kiosk last checked in within this many days.
        #[arg(long, default_value_t = 1)]
        session_days: u64,
    },
}

#[derive(Subcommand, Debug)]
enum SessionCmd {
    /// Show one or more sessions by ID.
    Get { ids: Vec<String> },
    /// List sessions. Without --location, lists across all enabled locations.
    List {
        #[arg(long)]
        location: Option<String>,
    },
    /// List kiosks whose sessions checked in within the last N minutes.
    /// Without --location, scans across all enabled locations.
    ListActive {
        /// Only show kiosks last seen within this many minutes.
        #[arg(long, default_value_t = 10)]
        minutes: u64,
        #[arg(long)]
        location: Option<String>,
    },
    /// Bulk-set (or clear) one JSON config key across active sessions (soft-deleted
    /// sessions are already invisible to `list_sessions`, which this uses). WRITES
    /// to the `session` table — pass the global `--dry-run` to preview instead.
    /// Unlike `list`/`list-active`, walks every location including disabled ones,
    /// so a session isn't skipped just because its location got disabled.
    SetConfigKey {
        /// Config key to set or clear, e.g. "theme".
        key: String,
        /// JSON value to assign, e.g. '"light"', 'true', or '42'. Must be valid
        /// JSON — a bare string needs its own quotes. Required unless --clear.
        #[arg(required_unless_present = "clear")]
        value: Option<String>,
        /// Remove the key entirely instead of setting it. Mutually exclusive with
        /// `value` — an attribute is omitted, never written as JSON `null` (see
        /// the CLAUDE.md note on optional DynamoDB attributes).
        #[arg(long, conflicts_with = "value")]
        clear: bool,
        /// Restrict to one location instead of every location.
        #[arg(long)]
        location: Option<String>,
    },
    /// Edit a single key-enrolled session's key-lifecycle state. WRITES to the
    /// `session` table (and, for --require-reactivation, the `ephemeral_state`
    /// table) — pass the global `--dry-run` to preview instead.
    Edit {
        /// Session ID to edit.
        id: String,
        /// Put the kiosk into the state reactivation expects: expire its key window
        /// (like two weeks offline) and record a live set-up request for its
        /// fingerprint (like the kiosk switched on and showing its QR code). Makes
        /// `reactivatable` true and the set-up page offer to bring the kiosk back, so
        /// confirming goes through the real `bindKioskDevice` instead of being faked.
        /// Fails for a keyless, soft-deleted, or already-released session — same as a
        /// real reactivation attempt would.
        #[arg(long)]
        require_reactivation: bool,
        #[arg(long, default_value_t = true, action = clap::ArgAction::Set)]
        dry_run: bool,
    },
    /// Retire every session that has been unable to authenticate for longer than the
    /// grace period: released or expired keys, and legacy JWT kiosks whose last token
    /// has lapsed. A retired session leaves its location's kiosk list but keeps its
    /// row, so its id still resolves. This is the same pass the checker Lambda runs
    /// daily. WRITES to the `session` table — pass the global `--dry-run` to preview
    /// instead.
    RetireStale {
        /// Days a session must have been unusable before it is retired.
        #[arg(long, default_value_t = seslogin::session_retire::GRACE_S / 86_400)]
        grace_days: u64,
    },
    /// Remove the `public_key` attribute left on session rows from before the key's
    /// public half moved to its `kiosk_key` row (plans/kiosk-key-binding.md, 4.3b).
    /// WRITES to the `session` table — pass the global `--dry-run` to count the rows
    /// instead.
    RemovePublicKeys,
}

#[derive(Subcommand, Debug)]
enum PeriodCmd {
    /// Show one or more periods by ID.
    Get { ids: Vec<String> },
    /// List periods for a location within the last N minutes (default 60).
    List {
        #[arg(long)]
        location: String,
        #[arg(long, default_value_t = 60)]
        minutes: u64,
        /// Only currently-active (not yet ended) periods.
        #[arg(long)]
        active: bool,
    },
    /// List the 5 most recent periods per enabled location within the last N minutes.
    ListRecent {
        #[arg(long, default_value_t = 60)]
        minutes: u64,
    },
    /// List periods for a person.
    ListForPerson {
        #[arg(long)]
        person: String,
    },
    /// List period IDs assigned to an NITC event (includes deleted periods with a participant).
    ListForNitcEvent {
        #[arg(long)]
        event: String,
    },
    /// Read period IDs from stdin (one per line; blank lines and `#` comments
    /// ignored) and write a CSV to stdout with person, start/end time, location,
    /// and category. Built for auditing periods with a broken reference (e.g.
    /// db-check's missing_reference finding): a reference that no longer
    /// resolves is left blank rather than failing the whole export.
    ExportCsv,
    /// Create an open sign-in period (no sign-out yet) for a person at a
    /// location, optionally backdated and optionally attributed to a kiosk.
    ///
    /// Built for exercising the kiosk "forgot to sign out" interstitial, which
    /// fires when someone scans to sign out more than 12h after signing in: run
    /// this with `--hours-ago 13`, then scan that member's ID at a kiosk for the
    /// same location. Unlike the read-only inspectors this WRITES to the
    /// `period` table; defaults to dry-run — pass `--dry-run false` to apply.
    CreateSignin {
        /// Person ID to sign in.
        #[arg(long)]
        person: String,
        /// Location the period is recorded at. The sign-out scan only sees it if
        /// the scanning kiosk belongs to this same location.
        #[arg(long)]
        location: String,
        /// Attribute the sign-in to this kiosk session. Optional.
        #[arg(long)]
        session: Option<String>,
        /// Backdate the sign-in by this many hours (fractional allowed). Omit to
        /// start the period now.
        #[arg(long)]
        hours_ago: Option<f64>,
        #[arg(long, default_value_t = true, action = clap::ArgAction::Set)]
        dry_run: bool,
    },
}

#[derive(Subcommand, Debug)]
enum CategoryCmd {
    /// Show one or more categories by ID.
    Get { ids: Vec<String> },
    /// List categories.
    List,
    /// Create a category. WRITES to the `category` table — pass the global
    /// `--dry-run` to preview instead.
    Create {
        /// Custom ID; auto-generated if omitted.
        #[arg(long)]
        id: Option<String>,
        name: String,
        /// Mark as a "virtual" category (aggregate/derived reporting, not a
        /// real sign-in activity).
        #[arg(long = "virtual")]
        is_virtual: bool,
        /// Attach to an NITC group (see `nitc-group list`), enabling NITC
        /// export for periods recorded under this category.
        #[arg(long)]
        nitc_group: Option<String>,
        /// SES NITC participant type recorded for this category's periods
        /// (see `ses participant-types` for valid values).
        #[arg(long)]
        nitc_participant_type: Option<String>,
    },
    /// Edit a category. Only the flags you pass are changed; every other field
    /// keeps its current value. WRITES to the `category` table — pass the
    /// global `--dry-run` to preview instead.
    Edit {
        id: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        enabled: Option<bool>,
        #[arg(long = "virtual")]
        is_virtual: Option<bool>,
        #[arg(long)]
        nitc_group: Option<String>,
        /// Detach from its NITC group. Mutually exclusive with `--nitc-group`.
        #[arg(long, conflicts_with = "nitc_group")]
        clear_nitc_group: bool,
        #[arg(long)]
        nitc_participant_type: Option<String>,
        /// Clear the NITC participant type. Mutually exclusive with
        /// `--nitc-participant-type`.
        #[arg(long, conflicts_with = "nitc_participant_type")]
        clear_nitc_participant_type: bool,
    },
}

#[derive(Subcommand, Debug)]
enum UserCmd {
    /// Show one or more users by ID.
    Get { ids: Vec<String> },
    /// Look up a user by email.
    GetByEmail { email: String },
    /// List users.
    List,
}

#[derive(Subcommand, Debug)]
enum ApiTokenCmd {
    /// Show one or more API tokens by ID.
    Get { ids: Vec<String> },
    /// List API tokens.
    List {
        /// Include revoked tokens. They are absent from `active-index`, so this
        /// scans the table instead of querying it.
        #[arg(long)]
        all: bool,
    },
}

#[derive(Subcommand, Debug)]
enum NitcGroupCmd {
    /// Show one or more NITC groups by ID.
    Get { ids: Vec<String> },
    /// List NITC groups.
    List,
    /// Create an NITC group. WRITES to the `nitc_group` table — pass the
    /// global `--dry-run` to preview instead.
    Create {
        /// Custom ID; auto-generated if omitted.
        #[arg(long)]
        id: Option<String>,
        /// SES NITC type (see `ses nitc-types` for valid values).
        nitc_type: String,
        /// SES tag ID to include (see `ses nitc-tags` or `nitc-tag list`).
        /// Repeat for multiple tags.
        #[arg(long = "tag")]
        tags: Vec<i32>,
    },
    /// Edit an NITC group's type and/or tags. Passing no `--tag` leaves the
    /// existing tags untouched; pass `--clear-tags` to remove them all.
    /// WRITES to the `nitc_group` table — pass the global `--dry-run` to
    /// preview instead.
    Edit {
        id: String,
        #[arg(long)]
        nitc_type: Option<String>,
        #[arg(long = "tag")]
        tags: Vec<i32>,
        /// Remove all tags. Mutually exclusive with `--tag`.
        #[arg(long, conflicts_with = "tags")]
        clear_tags: bool,
    },
    /// Delete an NITC group. This is a hard delete with no check for
    /// categories still pointing at it (same gap the admin UI has) — the
    /// command warns if any do, but does not block. WRITES to the
    /// `nitc_group` table — pass the global `--dry-run` to preview instead.
    Delete { id: String },
}

#[derive(Subcommand, Debug)]
enum NitcTagCmd {
    /// List NITC tags mirrored into our DB (the local copy `load-nitc-tags`
    /// populates from the SES API).
    List,
}

#[derive(Subcommand, Debug)]
enum KioskKeyCmd {
    /// Make `kiosk_key` agree with the session rows, which still decide which session
    /// holds which key (plans/kiosk-key-binding.md): bind missing, unbound and wrong
    /// rows to the session holding their key, and unbind rows naming a session that
    /// doesn't. A key more than one live session holds is reported and left alone, and
    /// exits non-zero. WRITES to the `kiosk_key` table — pass the global `--dry-run` to
    /// preview instead.
    Reconcile,
}

#[derive(Subcommand, Debug)]
enum TrophyCmd {
    /// List who holds each of a unit's trophies, and each trophy's recent reigns.
    List {
        #[arg(long)]
        location: String,
        /// Finished reigns to show per trophy.
        #[arg(long, default_value_t = 5)]
        reigns: usize,
    },
}

#[derive(Subcommand, Debug)]
enum SesCmd {
    /// List valid NITC types from the SES API (live) — used by `nitc-group
    /// create --nitc-type` / `edit --nitc-type`.
    NitcTypes,
    /// List valid NITC participant types from the SES API (live) — used by
    /// `category create --nitc-participant-type` / `edit
    /// --nitc-participant-type`.
    ParticipantTypes,
    /// List NITC tags directly from the SES API (live), rather than the local
    /// mirror `nitc-tag list` reads. The two are normally identical since
    /// `load-nitc-tags` syncs one from the other; this is for checking that
    /// sync is current, or when it hasn't been run yet.
    NitcTags,
}

#[derive(Subcommand, Debug)]
enum NitcEventCmd {
    /// Show one or more NITC events by ID.
    Get { ids: Vec<String> },
    /// Look up the NITC event for a (location, group, date).
    ForDay {
        #[arg(long)]
        location: String,
        #[arg(long)]
        group: String,
        /// Event date in YYYY-MM-DD.
        #[arg(long)]
        date: NaiveDate,
    },
    /// List every NITC event at a location, across all groups and dates.
    ForLocation {
        #[arg(long)]
        location: String,
    },
}

#[derive(Subcommand, Debug)]
enum ActivitySummaryCmd {
    /// List each user that would receive a daily activity-summary email and the
    /// units they're subscribed to. Users with no subscriptions are omitted.
    List,
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn relative(epoch_secs: u64) -> String {
    let now = now_secs();
    let secs = now.saturating_sub(epoch_secs);
    if secs < 120 {
        format!("{}s ago", secs)
    } else if secs < 7200 {
        format!("{}m ago", secs / 60)
    } else if secs < 172_800 {
        format!("{}h ago", secs / 3600)
    } else {
        format!("{}d ago", secs / 86400)
    }
}

/// Absolute datetime in the system local timezone (honors the `TZ` env var) plus the
/// raw Unix timestamp and a relative suffix, e.g.
/// `2026-06-12 14:30 +10:00 (1749716200, 2h ago)`.
fn fmt_ts(epoch_secs: u64) -> String {
    match DateTime::from_timestamp(epoch_secs as i64, 0) {
        Some(dt) => format!(
            "{} ({}, {})",
            dt.with_timezone(&Local).format("%Y-%m-%d %H:%M %Z"),
            epoch_secs,
            relative(epoch_secs)
        ),
        None => epoch_secs.to_string(),
    }
}

fn opt_ts(epoch_secs: Option<u64>) -> String {
    epoch_secs.map(fmt_ts).unwrap_or_else(|| "-".to_string())
}

/// Compact local datetime for a table cell, e.g. `2026-08-27 18:02`. Unlike [`fmt_ts`]
/// it drops the raw epoch and relative suffix, which are too wide for a table that
/// already has a column to spare.
fn short_ts(epoch_secs: u64) -> String {
    match DateTime::from_timestamp(epoch_secs as i64, 0) {
        Some(dt) => dt
            .with_timezone(&Local)
            .format("%Y-%m-%d %H:%M")
            .to_string(),
        None => epoch_secs.to_string(),
    }
}

/// Local calendar date only, e.g. `2025-01-02`.
fn short_date(epoch_secs: u64) -> String {
    match DateTime::from_timestamp(epoch_secs as i64, 0) {
        Some(dt) => dt.with_timezone(&Local).format("%Y-%m-%d").to_string(),
        None => epoch_secs.to_string(),
    }
}

/// The numbers, with their types, from a person's stored phones JSON, or the raw text
/// if it does not parse.
fn phone_numbers(json: Option<&str>) -> String {
    let Some(json) = json else {
        return "-".to_string();
    };
    match serde_json::from_str::<Vec<serde_json::Value>>(json) {
        Ok(phones) => phones
            .iter()
            .map(|p| {
                let number = p.get("number").and_then(|n| n.as_str()).unwrap_or("?");
                let types: Vec<&str> = p
                    .get("types")
                    .and_then(|t| t.as_array())
                    .map(|t| t.iter().filter_map(|t| t.as_str()).collect())
                    .unwrap_or_default();
                format!("{number} ({})", types.join(", "))
            })
            .collect::<Vec<_>>()
            .join("; "),
        Err(_) => json.to_string(),
    }
}

/// The tag names from a person's stored capability tags JSON, or the raw text if it
/// does not parse.
fn capability_tag_names(json: Option<&str>) -> String {
    let Some(json) = json else {
        return "-".to_string();
    };
    match serde_json::from_str::<Vec<serde_json::Value>>(json) {
        Ok(tags) => tags
            .iter()
            .filter_map(|t| t.get("name").and_then(|n| n.as_str()))
            .collect::<Vec<_>>()
            .join(", "),
        Err(_) => json.to_string(),
    }
}

fn opt_str(s: &Option<String>) -> String {
    s.clone().unwrap_or_else(|| "-".to_string())
}

fn opt_num(n: Option<u64>) -> String {
    n.map(|v| v.to_string()).unwrap_or_else(|| "-".to_string())
}

/// Append `(decoded)` to a value, where `decoded` comes from a lookup map.
fn decorate(value: &str, name: Option<&String>) -> String {
    match name {
        Some(n) => format!("{} ({})", value, n),
        None => value.to_string(),
    }
}

/// How many badges a person has earned, "-" if they have no badge state at all, or
/// "unreadable" if it is not in a shape this build understands.
fn badges_earned_str(id: &str, badge_state: Option<&str>) -> String {
    if badge_state.is_none() {
        return "-".to_string();
    }
    match badges::read_state(id, badge_state) {
        Some(state) => badges::awards_all_locations(&state).len().to_string(),
        None => "unreadable".to_string(),
    }
}

fn bool_str(b: bool) -> String {
    if b { "true" } else { "false" }.to_string()
}

// ── Reference lookups (batch helpers) ────────────────────────────────────────

async fn location_names(db: &impl Handler, ids: &[String]) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let unique: Vec<&String> = {
        let mut v: Vec<&String> = ids.iter().collect();
        v.sort();
        v.dedup();
        v
    };
    if unique.is_empty() {
        return map;
    }
    let refs: Vec<&str> = unique.iter().map(|s| s.as_str()).collect();
    if let Ok(locs) = db.get_locations(&refs).await {
        for loc in locs.into_iter().flatten() {
            map.insert(loc.id.clone(), loc.name.clone());
        }
    }
    map
}

/// Dedup IDs (DynamoDB BatchGetItem rejects duplicate keys) and return them as `&str`.
fn unique_refs(ids: &[String]) -> Vec<&str> {
    let mut v: Vec<&str> = ids.iter().map(|s| s.as_str()).collect();
    v.sort_unstable();
    v.dedup();
    v
}

async fn person_names(db: &impl Handler, ids: &[String]) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let refs = unique_refs(ids);
    if refs.is_empty() {
        return map;
    }
    if let Ok(persons) = db.get_persons(&refs).await {
        for p in persons.into_iter().flatten() {
            map.insert(p.id.clone(), format!("{} {}", p.first_name, p.last_name));
        }
    }
    map
}

async fn category_names(db: &impl Handler, ids: &[String]) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let refs = unique_refs(ids);
    if refs.is_empty() {
        return map;
    }
    if let Ok(cats) = db.get_categories(&refs).await {
        for c in cats.into_iter().flatten() {
            map.insert(c.id.clone(), c.name.clone());
        }
    }
    map
}

async fn session_names(db: &impl Handler, ids: &[String]) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let refs = unique_refs(ids);
    if refs.is_empty() {
        return map;
    }
    if let Ok(sessions) = db.get_sessions(&refs).await {
        for s in sessions.into_iter().flatten() {
            map.insert(s.id.clone(), s.name.clone());
        }
    }
    map
}

async fn user_emails(db: &impl Handler, ids: &[String]) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let refs = unique_refs(ids);
    if refs.is_empty() {
        return map;
    }
    if let Ok(users) = db.get_users(&refs).await {
        for u in users.into_iter().flatten() {
            map.insert(u.id.clone(), u.email.clone());
        }
    }
    map
}

/// Map NITC event IDs to their event date (the natural human identifier for an event).
async fn nitc_event_dates(db: &impl Handler, ids: &[String]) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let refs = unique_refs(ids);
    if refs.is_empty() {
        return map;
    }
    if let Ok(events) = db.get_nitc_events_by_ids(&refs).await {
        for e in events.into_iter().flatten() {
            map.insert(e.id.clone(), e.event_date.to_string());
        }
    }
    map
}

// ── Detail renderers ─────────────────────────────────────────────────────────
//
// Every renderer below destructures its record exhaustively — no `..` in any of the
// patterns. That is deliberate: adding a field to one of the `db.rs` structs then
// fails to compile here (E0027, "pattern does not mention field"), so a new field
// can't quietly go missing from `get`. Fields we intentionally don't print are
// bound as `field: _` with a reason, which keeps the trap armed for genuinely new
// ones. Please keep it that way rather than reaching for `..`.

async fn show_persons(db: &impl Handler, persons: &[Person]) {
    let loc_ids: Vec<String> = persons
        .iter()
        .flat_map(|p| p.member_location_ids())
        .map(str::to_string)
        .collect();
    let locs = location_names(db, &loc_ids).await;
    for (i, p) in persons.iter().enumerate() {
        if i > 0 {
            println!("{DIVIDER}");
        }
        let Person {
            id,
            location_id,
            first_name,
            last_name,
            registration_number,
            ses_api_person_id,
            email,
            mobile,
            phones,
            preferred_name,
            badge_state,
            capability_tags,
            deleted,
            missing_since,
            signed_in_reminders_off_at,
            badge_emails_off_at,
            secondary_location_ids,
            created_at,
            updated_at,
        } = p;
        let mut rows = vec![
            ("id", id.clone()),
            ("first_name", first_name.clone()),
            ("last_name", last_name.clone()),
            ("registration_number", opt_str(registration_number)),
            ("location_id", decorate(location_id, locs.get(location_id))),
            ("ses_api_person_id", opt_str(ses_api_person_id)),
            ("email", opt_str(email)),
            ("mobile", opt_str(mobile)),
            ("phones", phone_numbers(phones.as_deref())),
            ("preferred_name", opt_str(preferred_name)),
            // Summarised rather than dumped: the raw state is a JSON blob of per-location
            // counters that would swamp the rest of the record.
            (
                "badges_earned",
                badges_earned_str(id, badge_state.as_deref()),
            ),
            (
                "capability_tags",
                capability_tag_names(capability_tags.as_deref()),
            ),
            ("deleted", opt_ts(*deleted)),
            ("missing_since", opt_ts(*missing_since)),
            (
                "signed_in_reminders_off_at",
                opt_ts(*signed_in_reminders_off_at),
            ),
            ("badge_emails_off_at", opt_ts(*badge_emails_off_at)),
            (
                "secondary_location_ids",
                if secondary_location_ids.is_empty() {
                    "-".to_string()
                } else {
                    secondary_location_ids
                        .iter()
                        .map(|l| decorate(l, locs.get(l)))
                        .collect::<Vec<_>>()
                        .join(", ")
                },
            ),
            ("created_at", opt_ts(*created_at)),
            ("updated_at", opt_ts(*updated_at)),
        ];
        rows.extend(person_unit_rows(db, id).await);
        print_detail(&rows);
    }
}

/// A member's `person_unit` rows as detail rows, one per unit. The table may not exist
/// yet in every environment, so a failed read is shown rather than fatal.
async fn person_unit_rows(db: &impl Handler, person_id: &str) -> Vec<(&'static str, String)> {
    let units = match db.list_person_units(person_id).await {
        Ok(units) => units,
        Err(e) => return vec![("units", format!("(unreadable: {e})"))],
    };
    if units.is_empty() {
        return vec![("units", "-".to_string())];
    }
    units
        .iter()
        .enumerate()
        .map(|(n, u)| {
            let held: Vec<&str> = u
                .membership_type
                .iter()
                .chain(&u.ranks)
                .chain(&u.roles)
                .chain(&u.positions)
                .map(String::as_str)
                .collect();
            let line = format!(
                "{} [{}{}]{} {}",
                u.entity_name.as_deref().unwrap_or("?"),
                u.entity_id,
                u.location_id
                    .as_deref()
                    .map(|l| format!(" -> {l}"))
                    .unwrap_or_default(),
                if u.is_primary { " (primary)" } else { "" },
                held.join(", "),
            );
            (if n == 0 { "units" } else { "" }, line)
        })
        .collect()
}

async fn show_locations(_db: &impl Handler, locs: &[Location]) {
    for (i, l) in locs.iter().enumerate() {
        if i > 0 {
            println!("{DIVIDER}");
        }
        let Location {
            id,
            name,
            enabled,
            nitc_enabled,
            nitc_complete_on_export,
            gamification_enabled,
            badge_emails_enabled,
            sign_out_reminders_enabled,
            ses_api_headquarters_id,
            last_successful_member_sync,
            ses_details,
            directory_details,
            accreditations,
            created_at,
            updated_at,
        } = l;
        let address =
            |a: &Option<db::LocationAddress>| a.as_ref().and_then(|a| a.formatted.clone());
        print_detail(&[
            ("id", id.clone()),
            ("name", name.clone()),
            ("enabled", bool_str(*enabled)),
            ("nitc_enabled", opt_ts(*nitc_enabled)),
            (
                "nitc_complete_on_export",
                bool_str(*nitc_complete_on_export),
            ),
            ("gamification_enabled", bool_str(*gamification_enabled)),
            ("badge_emails_enabled", bool_str(*badge_emails_enabled)),
            (
                "sign_out_reminders_enabled",
                bool_str(*sign_out_reminders_enabled),
            ),
            ("ses_api_headquarters_id", opt_str(ses_api_headquarters_id)),
            (
                "last_successful_member_sync",
                opt_ts(*last_successful_member_sync),
            ),
            ("code", opt_str(&ses_details.code)),
            ("zone_location_id", opt_str(&ses_details.zone_location_id)),
            (
                "lat/long",
                match (ses_details.latitude, ses_details.longitude) {
                    (Some(lat), Some(long)) => format!("{lat}, {long}"),
                    _ => "-".to_string(),
                },
            ),
            (
                "ses_directory_entity_id",
                opt_str(&directory_details.entity_id),
            ),
            ("address", opt_str(&address(&directory_details.address))),
            (
                "postal_address",
                opt_str(&address(&directory_details.postal_address)),
            ),
            ("email", opt_str(&directory_details.email)),
            ("phone", opt_str(&directory_details.phone)),
            ("accreditations", opt_str(accreditations)),
            ("created_at", fmt_ts(*created_at)),
            ("updated_at", fmt_ts(*updated_at)),
        ]);
    }
}

async fn show_sessions(db: &impl Handler, sessions: &[Session]) {
    let loc_ids: Vec<String> = sessions.iter().map(|s| s.location_id.clone()).collect();
    let locs = location_names(db, &loc_ids).await;
    for (i, s) in sessions.iter().enumerate() {
        if i > 0 {
            println!("{DIVIDER}");
        }
        let Session {
            id,
            name,
            location_id,
            active,
            last_contact,
            client_version,
            client_info,
            client_info_updated_at,
            config,
            healthcheck_url,
            key_fingerprint,
            key_expires_at,
            key_released_at,
            retired_at,
            version,
            created_at,
            updated_at,
        } = s;
        let info = client_info.clone().unwrap_or_default();
        print_detail(&[
            ("id", id.clone()),
            ("name", name.clone()),
            ("location_id", decorate(location_id, locs.get(location_id))),
            ("active", bool_str(*active)),
            ("auth_method", session_auth_method(s, now_secs())),
            ("client_version", opt_str(client_version)),
            ("last_contact", opt_ts(*last_contact)),
            ("client_env", opt_str(&info.env)),
            ("client_origin", opt_str(&info.origin)),
            ("client_api_url", opt_str(&info.api_url)),
            ("client_profile", opt_str(&info.profile)),
            ("client_user_agent", opt_str(&info.user_agent)),
            ("client_screen", opt_str(&info.screen)),
            ("client_display_mode", opt_str(&info.display_mode)),
            ("client_timezone", opt_str(&info.timezone)),
            (
                "client_clock_skew_secs",
                info.clock_skew_secs
                    .map_or_else(|| "-".to_string(), |v| v.to_string()),
            ),
            ("client_uptime_secs", opt_num(info.uptime_secs)),
            ("client_pending_version", opt_str(&info.pending_version)),
            ("client_contact_failures", opt_num(info.contact_failures)),
            ("client_info_updated_at", opt_ts(*client_info_updated_at)),
            ("healthcheck_url", opt_str(healthcheck_url)),
            ("key_fingerprint", opt_str(key_fingerprint)),
            ("key_expires_at", opt_ts(*key_expires_at)),
            ("key_released_at", opt_ts(*key_released_at)),
            ("retired_at", opt_ts(*retired_at)),
            ("config", serde_json::to_string(config).unwrap_or_default()),
            ("version", version.to_string()),
            ("created_at", opt_ts(*created_at)),
            ("updated_at", opt_ts(*updated_at)),
        ]);
    }
}

async fn show_periods(db: &impl Handler, periods: &[Period]) {
    let person_ids: Vec<String> = periods.iter().filter_map(|p| p.person_id.clone()).collect();
    let person_map = person_names(db, &person_ids).await;

    let loc_ids: Vec<String> = periods.iter().map(|p| p.location_id.clone()).collect();
    let locs = location_names(db, &loc_ids).await;

    let cat_ids: Vec<String> = periods
        .iter()
        .filter_map(|p| p.category_id.clone())
        .collect();
    let cat_map = category_names(db, &cat_ids).await;

    let session_ids: Vec<String> = periods
        .iter()
        .flat_map(|p| {
            p.signed_in_session_id
                .iter()
                .chain(p.signed_out_session_id.iter())
                .cloned()
        })
        .collect();
    let session_map = session_names(db, &session_ids).await;

    let event_ids: Vec<String> = periods
        .iter()
        .filter_map(|p| p.nitc_event_id.clone())
        .collect();
    let event_map = nitc_event_dates(db, &event_ids).await;

    let opt_ref = |id: &Option<String>, map: &HashMap<String, String>| match id {
        Some(v) => decorate(v, map.get(v)),
        None => "-".to_string(),
    };

    for (i, p) in periods.iter().enumerate() {
        if i > 0 {
            println!("{DIVIDER}");
        }
        let Period {
            id,
            person_id,
            guest_name,
            comment,
            location_id,
            category_id,
            start_time,
            end_time,
            signed_in_session_id,
            signed_out_session_id,
            version,
            nitc_event_id,
            nitc_participant_id,
            nitc_exported_version,
            deleted,
            created_at,
            updated_at,
        } = p;
        let category = match category_id {
            Some(c) => decorate(c, cat_map.get(c)),
            None => "-".to_string(),
        };
        print_detail(&[
            ("id", id.clone()),
            (
                "person_id",
                match person_id {
                    Some(pid) => decorate(pid, person_map.get(pid)),
                    // A guest period has no person; show the guest's name instead.
                    None => format!("GUEST {}", guest_name.as_deref().unwrap_or("")),
                },
            ),
            ("location_id", decorate(location_id, locs.get(location_id))),
            ("category_id", category),
            ("comment", opt_str(comment)),
            ("start_time", fmt_ts(*start_time)),
            (
                "end_time",
                end_time.map(fmt_ts).unwrap_or_else(|| "active".to_string()),
            ),
            (
                "signed_in_session_id",
                opt_ref(signed_in_session_id, &session_map),
            ),
            (
                "signed_out_session_id",
                opt_ref(signed_out_session_id, &session_map),
            ),
            ("version", version.to_string()),
            ("nitc_event_id", opt_ref(nitc_event_id, &event_map)),
            (
                "nitc_participant_id",
                nitc_participant_id
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "-".to_string()),
            ),
            ("nitc_exported_version", opt_num(*nitc_exported_version)),
            ("deleted", opt_ts(*deleted)),
            ("created_at", opt_ts(*created_at)),
            ("updated_at", opt_ts(*updated_at)),
        ]);
    }
}

async fn show_categories(db: &impl Handler, cats: &[Category]) {
    let group_ids: Vec<String> = cats
        .iter()
        .filter_map(|c| c.nitc_group_id.clone())
        .collect();
    let mut group_types: HashMap<String, String> = HashMap::new();
    for gid in &group_ids {
        if let Ok(Some(g)) = db.get_nitc_group(gid).await {
            group_types.insert(g.id.clone(), g.nitc_type.clone());
        }
    }
    for (i, c) in cats.iter().enumerate() {
        if i > 0 {
            println!("{DIVIDER}");
        }
        let Category {
            id,
            name,
            enabled,
            is_virtual,
            nitc_participant_type,
            nitc_group_id,
            group_name,
            short_name,
            icon,
            created_at,
            updated_at,
        } = c;
        let group = match nitc_group_id {
            Some(g) => decorate(g, group_types.get(g)),
            None => "-".to_string(),
        };
        print_detail(&[
            ("id", id.clone()),
            ("name", name.clone()),
            ("enabled", bool_str(*enabled)),
            ("is_virtual", bool_str(*is_virtual)),
            ("nitc_group_id", group),
            ("nitc_participant_type", opt_str(nitc_participant_type)),
            ("group_name", opt_str(group_name)),
            ("short_name", opt_str(short_name)),
            ("icon", opt_str(icon)),
            ("created_at", fmt_ts(*created_at)),
            ("updated_at", fmt_ts(*updated_at)),
        ]);
    }
}

async fn show_users(db: &impl Handler, users: &[User]) {
    let grant_ids: Vec<String> = users
        .iter()
        .flat_map(|u| {
            u.location_grants
                .iter()
                .chain(u.location_read_only_grants.iter())
                .cloned()
        })
        .collect();
    let locs = location_names(db, &grant_ids).await;
    for (i, u) in users.iter().enumerate() {
        if i > 0 {
            println!("{DIVIDER}");
        }
        let User {
            id,
            email,
            is_super,
            is_dev,
            enabled,
            location_grants,
            location_read_only_grants,
            access_time,
            email_config,
            disaggregate_virtual_periods,
            created_at,
            updated_at,
        } = u;
        let grants = if location_grants.is_empty() {
            "-".to_string()
        } else {
            location_grants
                .iter()
                .map(|g| decorate(g, locs.get(g)))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let read_only_grants = if location_read_only_grants.is_empty() {
            "-".to_string()
        } else {
            location_read_only_grants
                .iter()
                .map(|g| decorate(g, locs.get(g)))
                .collect::<Vec<_>>()
                .join(", ")
        };
        print_detail(&[
            ("id", id.clone()),
            ("email", email.clone()),
            ("is_super", bool_str(*is_super)),
            ("is_dev", bool_str(*is_dev)),
            ("enabled", bool_str(*enabled)),
            ("location_grants", grants),
            ("location_read_only_grants", read_only_grants),
            ("access_time", opt_ts(*access_time)),
            (
                "email_config",
                serde_json::to_string(email_config).unwrap_or_default(),
            ),
            (
                "disaggregate_virtual_periods",
                bool_str(*disaggregate_virtual_periods),
            ),
            ("created_at", fmt_ts(*created_at)),
            ("updated_at", fmt_ts(*updated_at)),
        ]);
    }
}

async fn show_api_tokens(db: &impl Handler, tokens: &[ApiToken]) {
    let grant_ids: Vec<String> = tokens
        .iter()
        .flat_map(|t| t.location_grants.clone())
        .collect();
    let locs = location_names(db, &grant_ids).await;
    let creator_ids: Vec<String> = tokens
        .iter()
        .map(|t| t.created_by_user_id.clone())
        .collect();
    let creators = user_emails(db, &creator_ids).await;
    for (i, t) in tokens.iter().enumerate() {
        if i > 0 {
            println!("{DIVIDER}");
        }
        let ApiToken {
            id,
            name,
            // The stored secret hash; deliberately never printed.
            token_hash: _,
            location_grants,
            read_only,
            created_at,
            created_by_user_id,
            expires_at,
            revoked_at,
            last_used_at,
        } = t;
        let grants = if location_grants.is_empty() {
            "-".to_string()
        } else {
            location_grants
                .iter()
                .map(|g| decorate(g, locs.get(g)))
                .collect::<Vec<_>>()
                .join(", ")
        };
        print_detail(&[
            ("id", id.clone()),
            ("name", name.clone()),
            ("read_only", bool_str(*read_only)),
            ("location_grants", grants),
            ("created_at", fmt_ts(*created_at)),
            (
                "created_by_user_id",
                decorate(created_by_user_id, creators.get(created_by_user_id)),
            ),
            ("expires_at", opt_ts(*expires_at)),
            ("revoked_at", opt_ts(*revoked_at)),
            ("last_used_at", opt_ts(*last_used_at)),
        ]);
    }
}

async fn show_nitc_groups(db: &impl Handler, groups: &[NitcGroup]) -> Result<()> {
    // Resolve tag IDs to names (single full-table fetch), only if needed.
    let tag_names: HashMap<i32, String> = if groups.iter().any(|g| !g.nitc_tag_ids.is_empty()) {
        db.list_nitc_tags()
            .await?
            .into_iter()
            .map(|t| (t.id, t.name))
            .collect()
    } else {
        HashMap::new()
    };
    for (i, g) in groups.iter().enumerate() {
        if i > 0 {
            println!("{DIVIDER}");
        }
        let NitcGroup {
            id,
            nitc_type,
            nitc_tag_ids,
            created_at,
            updated_at,
        } = g;
        print_detail(&[
            ("id", id.clone()),
            ("nitc_type", nitc_type.clone()),
            (
                "nitc_tag_ids",
                nitc_tag_ids
                    .iter()
                    .map(|t| decorate(&t.to_string(), tag_names.get(t)))
                    .collect::<Vec<_>>()
                    .join(", "),
            ),
            ("created_at", opt_ts(*created_at)),
            ("updated_at", opt_ts(*updated_at)),
        ]);
    }
    Ok(())
}

async fn show_nitc_events(db: &impl Handler, events: &[NitcEvent]) {
    let loc_ids: Vec<String> = events.iter().map(|e| e.location_id.clone()).collect();
    let locs = location_names(db, &loc_ids).await;
    let mut group_types: HashMap<String, String> = HashMap::new();
    for e in events {
        if !group_types.contains_key(&e.nitc_group_id)
            && let Ok(Some(g)) = db.get_nitc_group(&e.nitc_group_id).await
        {
            group_types.insert(g.id.clone(), g.nitc_type.clone());
        }
    }
    for (i, e) in events.iter().enumerate() {
        if i > 0 {
            println!("{DIVIDER}");
        }
        let NitcEvent {
            id,
            location_id,
            nitc_group_id,
            event_date,
            ses_api_nitc_id,
            version,
            synced_version,
            created_at,
            updated_at,
        } = e;
        print_detail(&[
            ("id", id.clone()),
            ("location_id", decorate(location_id, locs.get(location_id))),
            (
                "nitc_group_id",
                decorate(nitc_group_id, group_types.get(nitc_group_id)),
            ),
            ("event_date", event_date.to_string()),
            (
                "ses_api_nitc_id",
                ses_api_nitc_id
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "-".to_string()),
            ),
            ("version", version.to_string()),
            ("synced_version", opt_num(*synced_version)),
            ("created_at", opt_ts(*created_at)),
            ("updated_at", opt_ts(*updated_at)),
        ]);
    }
}

// ── main ─────────────────────────────────────────────────────────────────────

#[tokio::main]
async fn main() -> Result<()> {
    // Every write the CLI makes is audited as the `cli` system actor.
    audit::scope(AuditContext::system("cli"), run_cli()).await
}

async fn run_cli() -> Result<()> {
    tracing_subscriber::fmt::init();
    seslogin::load_cli_env();

    let cli = Cli::parse();

    // ID generation is self-contained and needs no DB — handle it before requiring DB_PREFIX.
    if let Object::Id { count } = &cli.object {
        for _ in 0..*count {
            println!("{}", dynamodb::new_id());
        }
        return Ok(());
    }

    // SES reference-data lookups talk to SES directly and touch no DB — handle
    // before requiring DB_PREFIX.
    if let Object::Ses { cmd } = &cli.object {
        return run_ses(cmd).await;
    }

    let db_prefix = cli
        .db_prefix
        .clone()
        .or_else(|| std::env::var("DB_PREFIX").ok())
        .ok_or_else(|| anyhow!("DB_PREFIX is required (flag or env var)"))?;

    // Issuing a period-link token is a write path, so it opens its own handler
    // (read-only under --dry-run) rather than the read-only one the inspectors share.
    if let Object::PeriodLink { cmd } = &cli.object {
        return run_period_link(&db_prefix, cmd, cli.dry_run).await;
    }

    // Same story for the session config bulk-write.
    if let Object::Session {
        cmd:
            SessionCmd::SetConfigKey {
                key,
                value,
                clear,
                location,
            },
    } = &cli.object
    {
        return run_session_set_config_key(
            &db_prefix,
            key,
            value.as_deref(),
            *clear,
            location.clone(),
            cli.dry_run,
        )
        .await;
    }

    if let Object::Person {
        cmd: PersonCmd::StampEmailKeys,
    } = &cli.object
    {
        return run_person_stamp_email_keys(&db_prefix, cli.dry_run).await;
    }

    // And for reconciling the kiosk_key shadow.
    if let Object::KioskKey {
        cmd: KioskKeyCmd::Reconcile,
    } = &cli.object
    {
        return run_kiosk_key_reconcile(&db_prefix, cli.dry_run).await;
    }

    // And for retiring dead sessions.
    if let Object::Session {
        cmd: SessionCmd::RetireStale { grace_days },
    } = &cli.object
    {
        return run_session_retire_stale(&db_prefix, *grace_days, cli.dry_run).await;
    }
    if let Object::Session {
        cmd: SessionCmd::RemovePublicKeys,
    } = &cli.object
    {
        let db = dynamodb::Handler::new(&db_prefix, cli.dry_run).await;
        let (found, removed) = db.remove_session_public_keys().await?;
        if cli.dry_run {
            println!("[dry-run] {found} session row(s) still have a public_key");
        } else {
            println!(
                "removed public_key from {removed} of {found} session row(s); the rest changed meanwhile"
            );
        }
        return Ok(());
    }

    // And for wiping badge state.
    if let Object::Person {
        cmd: PersonCmd::ClearBadges { location },
    } = &cli.object
    {
        return run_person_clear_badges(&db_prefix, location.as_deref(), cli.dry_run).await;
    }

    // Category and NITC group writes: same story, each opens its own handler
    // (read-only under --dry-run) rather than the shared read-only one.
    if let Object::Category {
        cmd:
            CategoryCmd::Create {
                id,
                name,
                is_virtual,
                nitc_group,
                nitc_participant_type,
            },
    } = &cli.object
    {
        return run_category_create(
            &db_prefix,
            id.as_deref(),
            name,
            *is_virtual,
            nitc_group.as_deref(),
            nitc_participant_type.as_deref(),
            cli.dry_run,
        )
        .await;
    }

    if let Object::Category {
        cmd:
            CategoryCmd::Edit {
                id,
                name,
                enabled,
                is_virtual,
                nitc_group,
                clear_nitc_group,
                nitc_participant_type,
                clear_nitc_participant_type,
            },
    } = &cli.object
    {
        return run_category_edit(
            &db_prefix,
            id,
            name.clone(),
            *enabled,
            *is_virtual,
            nitc_group.clone(),
            *clear_nitc_group,
            nitc_participant_type.clone(),
            *clear_nitc_participant_type,
            cli.dry_run,
        )
        .await;
    }

    if let Object::NitcGroup {
        cmd:
            NitcGroupCmd::Create {
                id,
                nitc_type,
                tags,
            },
    } = &cli.object
    {
        return run_nitc_group_create(&db_prefix, id.as_deref(), nitc_type, tags, cli.dry_run)
            .await;
    }

    if let Object::NitcGroup {
        cmd:
            NitcGroupCmd::Edit {
                id,
                nitc_type,
                tags,
                clear_tags,
            },
    } = &cli.object
    {
        return run_nitc_group_edit(
            &db_prefix,
            id,
            nitc_type.as_deref(),
            tags,
            *clear_tags,
            cli.dry_run,
        )
        .await;
    }

    if let Object::NitcGroup {
        cmd: NitcGroupCmd::Delete { id },
    } = &cli.object
    {
        return run_nitc_group_delete(&db_prefix, id, cli.dry_run).await;
    }

    // Another write path: creating a backdated open sign-in. Opens its own
    // handler (read_only while dry-run) instead of the shared read-only one.
    if let Object::Period {
        cmd:
            PeriodCmd::CreateSignin {
                person,
                location,
                session,
                hours_ago,
                dry_run,
            },
    } = &cli.object
    {
        return run_period_create_signin(
            &db_prefix,
            person,
            location,
            session.as_deref(),
            *hours_ago,
            *dry_run,
        )
        .await;
    }

    // Another write path: forcing a session into the reactivation state. Opens
    // its own handler (read_only while dry-run) instead of the shared read-only one.
    if let Object::Session {
        cmd:
            SessionCmd::Edit {
                id,
                require_reactivation,
                dry_run,
            },
    } = &cli.object
    {
        return run_session_edit(&db_prefix, id, *require_reactivation, *dry_run).await;
    }

    let db = dynamodb::Handler::new(&db_prefix, true).await;

    let metrics = Arc::new(RequestMetrics::default());
    request_metrics::METRICS
        .scope(metrics.clone(), async move { run(&db, cli.object).await })
        .await?;

    tracing::info!(
        "total rru={:.1} wru={:.1}",
        metrics.read_units(),
        metrics.write_units(),
    );

    Ok(())
}

/// Walk a table with repeated scan pages, reporting rows that fail to hydrate.
///
/// Every table is walked by the same loop; only the page-fetching closure differs, so
/// the pagination contract is exercised identically for each. Note the loop ends on
/// `next == None` and never on an empty page: DynamoDB's `Limit` counts items examined,
/// so a page can legitimately come back with no rows and more still to read.
async fn run_scan(
    db: &impl Handler,
    table: ScanTableArg,
    limit: i32,
    max_pages: Option<usize>,
) -> Result<()> {
    let mut cursor: Option<ScanCursor> = None;
    let mut pages = 0usize;
    let mut ok = 0usize;
    let mut failed = 0usize;

    loop {
        // Each arm hydrates a different type, so collapse to the counts and errors
        // rather than trying to return one page type from all five.
        let (rows, next): (Vec<Result<(), String>>, _) = match table {
            ScanTableArg::Person => {
                let page = db.scan_persons(cursor.clone(), limit).await?;
                (scan_outcomes(page.rows), page.next)
            }
            ScanTableArg::Period => {
                let page = db.scan_periods(cursor.clone(), limit).await?;
                (scan_outcomes(page.rows), page.next)
            }
            ScanTableArg::Session => {
                let page = db.scan_sessions(cursor.clone(), limit).await?;
                (scan_outcomes(page.rows), page.next)
            }
            ScanTableArg::UserToken => {
                let page = db.scan_user_tokens(cursor.clone(), limit).await?;
                (scan_outcomes(page.rows), page.next)
            }
            ScanTableArg::NitcEvent => {
                let page = db.scan_nitc_events(cursor.clone(), limit).await?;
                (scan_outcomes(page.rows), page.next)
            }
        };

        for row in rows {
            match row {
                Ok(()) => ok += 1,
                Err(msg) => {
                    failed += 1;
                    println!("hydration error: {msg}");
                }
            }
        }

        pages += 1;
        cursor = next;
        if cursor.is_none() {
            break;
        }
        if max_pages.is_some_and(|max| pages >= max) {
            eprintln!("stopping after {pages} page(s); more rows remain");
            break;
        }
    }

    println!("scan complete table={table:?} pages={pages} rows={ok} hydration_errors={failed}");
    Ok(())
}

/// Reduce a hydrated page to per-row success/failure, discarding the records themselves.
fn scan_outcomes<T>(rows: Vec<seslogin::db::Result<T>>) -> Vec<Result<(), String>> {
    rows.into_iter()
        .map(|r| r.map(|_| ()).map_err(|e| e.to_string()))
        .collect()
}

/// Write `email_key` on every person whose email is set. Opens its own handler with
/// `read_only = dry_run`, so a dry run only counts the rows it would stamp. Rows are
/// stamped whether or not they already carry a key: the scan does not return it, and
/// rewriting the same derived value is harmless.
async fn run_person_stamp_email_keys(db_prefix: &str, dry_run: bool) -> Result<()> {
    let db = AuditingHandler::new(dynamodb::Handler::new(db_prefix, dry_run).await);
    let mut cursor: Option<ScanCursor> = None;
    let mut stamped = 0usize;
    let mut no_email = 0usize;
    let mut unreadable = 0usize;
    loop {
        let page = db.scan_persons(cursor.clone(), 500).await?;
        for row in page.rows {
            match row {
                Ok(person) => match &person.email {
                    Some(email) => {
                        if !dry_run {
                            match db.stamp_person_email_key(&person.id, email).await {
                                // Their email changed since the scan read it; that write
                                // stamped the key itself.
                                Err(seslogin::db::Error::NotFound(_)) => continue,
                                other => other?,
                            }
                        }
                        stamped += 1;
                    }
                    None => no_email += 1,
                },
                Err(e) => {
                    eprintln!("skipping unreadable person row: {e}");
                    unreadable += 1;
                }
            }
        }
        match page.next {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    let verb = if dry_run { "would stamp" } else { "stamped" };
    println!(
        "{verb} {stamped} people, {no_email} have no email, skipped {unreadable} unreadable rows"
    );
    Ok(())
}

/// Bulk-set or clear one JSON config key across active sessions. Opens its own DB
/// handler since this writes to the `session` table when not in dry-run mode;
/// `read_only` on the handler is set to `dry_run` itself, so a dry run cannot write
/// even if a bug elsewhere tried to.
///
/// `value_json` and `clear` are mutually exclusive and clap enforces that exactly
/// one is given, so `value_json.is_some() == !clear` always holds here.
async fn run_kiosk_key_reconcile(db_prefix: &str, dry_run: bool) -> Result<()> {
    let db = AuditingHandler::new(dynamodb::Handler::new(db_prefix, dry_run).await);
    let summary = seslogin::kiosk_key_reconcile::run(&db, now_secs(), dry_run).await?;
    let plan = &summary.plan;

    let mut rows: Vec<Vec<String>> = plan
        .bind
        .iter()
        .map(|b| {
            vec![
                b.fingerprint.clone(),
                "bind".to_string(),
                b.session_id.clone(),
                b.reason.describe(),
            ]
        })
        .collect();
    rows.extend(plan.unbind.iter().map(|k| {
        vec![
            k.fingerprint.clone(),
            "unbind".to_string(),
            k.session_id.clone().unwrap_or_default(),
            "session doesn't hold it".to_string(),
        ]
    }));
    rows.extend(plan.duplicates.iter().map(|(fingerprint, ids)| {
        vec![
            fingerprint.clone(),
            "LEFT ALONE".to_string(),
            ids.join(", "),
            "held by more than one live session".to_string(),
        ]
    }));
    rows.extend(plan.keyless.iter().map(|id| {
        vec![
            String::new(),
            "LEFT ALONE".to_string(),
            id.clone(),
            "no kiosk_key row with its public key: set the kiosk up again".to_string(),
        ]
    }));
    print_table(&["fingerprint", "action", "session", "why"], &rows);

    let changes = plan.bind.len() + plan.unbind.len();
    println!(
        "\n{} session(s) and {} kiosk_key row(s) scanned; {}{}{}{}",
        summary.sessions_scanned,
        summary.keys_scanned,
        if dry_run {
            format!("{changes} would be repaired")
        } else {
            format!("{} repaired", summary.repaired)
        },
        if summary.skipped_changed > 0 {
            format!(
                "; {} left alone (changed since the scan)",
                summary.skipped_changed
            )
        } else {
            String::new()
        },
        if summary.failed > 0 {
            format!("; {} failed", summary.failed)
        } else {
            String::new()
        },
        if summary.unreadable > 0 {
            format!("; {} unreadable row(s)", summary.unreadable)
        } else {
            String::new()
        },
    );
    if summary.needs_attention() {
        return Err(anyhow!(
            "kiosk_key reconcile needs attention: see the rows marked LEFT ALONE and the log"
        ));
    }
    Ok(())
}

async fn run_session_retire_stale(db_prefix: &str, grace_days: u64, dry_run: bool) -> Result<()> {
    let db = AuditingHandler::new(dynamodb::Handler::new(db_prefix, dry_run).await);
    let now = now_secs();
    let summary = seslogin::session_retire::run(&db, now, grace_days * 86_400, dry_run).await?;

    let loc_ids: Vec<String> = summary
        .planned
        .iter()
        .map(|(s, _)| s.location_id.clone())
        .collect();
    let locs = location_names(&db, &loc_ids).await;
    let rows: Vec<Vec<String>> = summary
        .planned
        .iter()
        .map(|(s, plan)| {
            vec![
                s.id.clone(),
                s.name.clone(),
                locs.get(&s.location_id)
                    .cloned()
                    .unwrap_or_else(|| s.location_id.clone()),
                plan.reason.as_str().to_string(),
                relative(plan.unusable_since),
                s.last_contact
                    .map(relative)
                    .unwrap_or_else(|| "never".to_string()),
            ]
        })
        .collect();
    print_table(
        &[
            "id",
            "name",
            "location",
            "reason",
            "unusable_since",
            "last_contact",
        ],
        &rows,
    );
    println!(
        "\n{} session(s) scanned; {} {}{}{}",
        summary.scanned,
        if dry_run {
            summary.planned.len()
        } else {
            summary.retired
        },
        if dry_run {
            "would be retired"
        } else {
            "retired"
        },
        if summary.skipped_changed > 0 {
            format!(
                "; {} left alone (changed since the scan)",
                summary.skipped_changed
            )
        } else {
            String::new()
        },
        if summary.has_errors() {
            format!(
                "; {} failed, {} unreadable — see the log",
                summary.failed, summary.unreadable
            )
        } else {
            String::new()
        },
    );
    if summary.has_errors() {
        return Err(anyhow!("session retirement finished with errors"));
    }
    Ok(())
}

async fn run_session_set_config_key(
    db_prefix: &str,
    key: &str,
    value_json: Option<&str>,
    clear: bool,
    location: Option<String>,
    dry_run: bool,
) -> Result<()> {
    let value: Option<serde_json::Value> = value_json
        .map(|v| {
            serde_json::from_str(v).map_err(|e| {
                anyhow!(
                    "--value {v:?} is not valid JSON ({e}) — a bare string needs its \
                     own quotes, e.g. value '\"light\"'"
                )
            })
        })
        .transpose()?;
    debug_assert_eq!(value.is_some(), !clear);

    let db = AuditingHandler::new(dynamodb::Handler::new(db_prefix, dry_run).await);

    let mut sessions = match location {
        Some(loc) => db.list_sessions(ListSessionsQuery::ByLocation(loc)).await?,
        None => {
            let locations = db.list_locations(ListLocationsFilter::All).await?;
            let mut all = Vec::new();
            for loc in &locations {
                all.extend(
                    db.list_sessions(ListSessionsQuery::ByLocation(loc.id.clone()))
                        .await?,
                );
            }
            all
        }
    };
    // Kiosks retired by a re-enrollment stay in the listing but no computer reads their
    // config, so leave them out rather than reporting phantom changes.
    sessions.retain(|s| s.is_live());

    let describe = |v: Option<&serde_json::Value>| {
        v.map(|v| v.to_string())
            .unwrap_or_else(|| "<omitted>".to_string())
    };

    let mut changed = 0usize;
    let mut unchanged = 0usize;
    for session in &sessions {
        let current = session.config.get(key);
        let already_matches = match &value {
            Some(v) => current == Some(v),
            None => current.is_none(),
        };
        if already_matches {
            unchanged += 1;
            continue;
        }
        changed += 1;
        println!(
            "{} session={} ({}) {key}: {} -> {}",
            if dry_run {
                if clear {
                    "[dry-run] would clear"
                } else {
                    "[dry-run] would set"
                }
            } else if clear {
                "clearing"
            } else {
                "setting"
            },
            session.id,
            session.name,
            describe(current),
            describe(value.as_ref()),
        );
        if !dry_run {
            let mut next_config = session.config.clone();
            match &value {
                Some(v) => {
                    next_config.insert(key.to_string(), v.clone());
                }
                None => {
                    next_config.remove(key);
                }
            }
            db.update_session(
                &session.id,
                SessionUpdateShape::Fields {
                    name: &session.name,
                    config: &next_config,
                    healthcheck_url: session.healthcheck_url.as_deref(),
                },
            )
            .await?;
        }
    }

    println!(
        "\n{} complete: {} session(s) examined, {changed} to change, {unchanged} already matched.",
        if dry_run { "dry-run" } else { "apply" },
        sessions.len(),
    );
    Ok(())
}

/// Clear the badge state of every member of the badge-enabled locations. See
/// [`PersonCmd::ClearBadges`]. Like `set-config-key`, opens its own handler, read-only
/// under `--dry-run`.
async fn run_person_clear_badges(
    db_prefix: &str,
    location: Option<&str>,
    dry_run: bool,
) -> Result<()> {
    let db = AuditingHandler::new(dynamodb::Handler::new(db_prefix, dry_run).await);

    // Disabled locations too: the flag says whose members hold badges, not whether
    // the unit is currently live.
    let mut locations: Vec<Location> = db
        .list_locations(ListLocationsFilter::All)
        .await?
        .into_iter()
        .filter(|l| l.gamification_enabled)
        .collect();
    if let Some(id) = location {
        locations.retain(|l| l.id == id);
        if locations.is_empty() {
            return Err(anyhow!(
                "location {id} does not exist or does not have badges enabled"
            ));
        }
    }
    locations.sort_by(|a, b| a.name.cmp(&b.name));

    let mut examined = 0usize;
    let mut targets: Vec<(Person, &str)> = Vec::new();
    for loc in &locations {
        let people = db.list_people_for_location(&loc.id, false).await?;
        examined += people.len();
        targets.extend(
            people
                .into_iter()
                .filter(|p| p.badge_state.is_some())
                .map(|p| (p, loc.name.as_str())),
        );
    }

    let rows: Vec<Vec<String>> = targets
        .iter()
        .map(|(p, loc_name)| {
            vec![
                p.id.clone(),
                format!("{} {}", p.first_name, p.last_name),
                loc_name.to_string(),
                badges_earned_str(&p.id, p.badge_state.as_deref()),
            ]
        })
        .collect();
    print_table(&["id", "name", "location", "badges_earned"], &rows);

    if !dry_run {
        for (p, _) in &targets {
            clear_badge_state(&db, p).await?;
        }
    }
    println!(
        "\n{} complete: {} location(s) with badges enabled, {examined} member(s) examined, \
         {} badge state(s) {}.",
        if dry_run { "dry-run" } else { "apply" },
        locations.len(),
        targets.len(),
        if dry_run {
            "would be cleared"
        } else {
            "cleared"
        },
    );
    Ok(())
}

/// Removes `person`'s badge state. The write is conditional on the stored state being
/// the one last read, so a kiosk scan or the nightly evaluator updating the member
/// meanwhile is a conflict: re-read and clear whatever they wrote. Unlike
/// `badge_store::update`, this never parses the state, so it clears one this build
/// can't read as well — there is nothing in it worth keeping.
async fn clear_badge_state(db: &impl Handler, person: &Person) -> Result<()> {
    const MAX_ATTEMPTS: u32 = 5;
    let mut expected = person.badge_state.clone();
    for attempt in 1..=MAX_ATTEMPTS {
        let Some(current) = expected.as_deref() else {
            return Ok(());
        };
        match db
            .update_person(
                &person.id,
                PersonUpdateShape::BadgeState {
                    badge_state: None,
                    expected: Some(current),
                },
            )
            .await
        {
            Ok(()) => return Ok(()),
            Err(db::Error::Conflict(_)) if attempt < MAX_ATTEMPTS => {
                // Person reads are eventually consistent; give the winning write a
                // moment to show up before re-reading.
                tokio::time::sleep(std::time::Duration::from_millis(50 * u64::from(attempt))).await;
                expected = db
                    .get_persons(&[&person.id])
                    .await?
                    .into_iter()
                    .flatten()
                    .next()
                    .and_then(|p| p.badge_state);
            }
            Err(e) => return Err(e.into()),
        }
    }
    unreachable!("the last attempt returns")
}

/// Issue a period-link token. Opens a WRITABLE DB handler because issuing persists a
/// hashed record to `ephemeral_state`. The raw token is printed to stdout; a
/// human-readable summary goes to stderr.
///
/// A dry run prints no token at all: the token only works because its hash was
/// persisted, so a token issued without the write would be a link that 404s.
async fn run_period_link(db_prefix: &str, cmd: &PeriodLinkCmd, dry_run: bool) -> Result<()> {
    let db = AuditingHandler::new(dynamodb::Handler::new(db_prefix, dry_run).await);
    match cmd {
        PeriodLinkCmd::Issue {
            period_id,
            base_url,
        } => {
            if dry_run {
                // Mirror the existence check the real path does first, so a dry run
                // still catches the common mistake of a wrong or stale period ID.
                if db
                    .get_periods(&[period_id])
                    .await?
                    .first()
                    .is_none_or(|p: &Option<Period>| p.is_none())
                {
                    return Err(anyhow!("Period {period_id} not found"));
                }
                eprintln!(
                    "[dry-run] Would issue a link token for period {period_id} \
                     (valid {}h; row TTL {}d). No token is printed: it would not \
                     work without the `ephemeral_state` write.",
                    seslogin::period_link::TOKEN_LIFETIME_S / 3600,
                    seslogin::period_link::STATE_TTL_S / 86400,
                );
                return Ok(());
            }
            let token = seslogin::period_link::issue_period_link_token(&db, period_id).await?;
            match base_url {
                // The token goes in the fragment: browsers never send it to the
                // server, so it stays out of access logs and `Referer` headers.
                Some(base) => println!("{}/period#{token}", base.trim_end_matches('/')),
                None => println!("{token}"),
            }
            eprintln!(
                "Issued link token for period {period_id} (valid {}h; row TTL {}d).",
                seslogin::period_link::TOKEN_LIFETIME_S / 3600,
                seslogin::period_link::STATE_TTL_S / 86400,
            );
        }
    }
    Ok(())
}

/// Create an open (not yet signed-out) sign-in period, optionally backdated.
/// Opens its own DB handler in `read_only = dry_run` mode, so a dry run cannot
/// write even if a bug tried to; the write itself is also skipped while dry-run.
async fn run_period_create_signin(
    db_prefix: &str,
    person_id: &str,
    location_id: &str,
    session_id: Option<&str>,
    hours_ago: Option<f64>,
    dry_run: bool,
) -> Result<()> {
    if hours_ago.is_some_and(|h| !h.is_finite() || h < 0.0) {
        return Err(anyhow!("--hours-ago must be a non-negative number"));
    }

    let db = AuditingHandler::new(dynamodb::Handler::new(db_prefix, dry_run).await);

    let person = db
        .get_persons(&[person_id])
        .await?
        .into_iter()
        .flatten()
        .next()
        .ok_or_else(|| anyhow!("no person with id {person_id}"))?;
    let location = db
        .get_locations(&[location_id])
        .await?
        .into_iter()
        .flatten()
        .next()
        .ok_or_else(|| anyhow!("no location with id {location_id}"))?;

    if let Some(sid) = session_id {
        let session = db
            .get_sessions(&[sid])
            .await?
            .into_iter()
            .flatten()
            .next()
            .ok_or_else(|| anyhow!("no session with id {sid}"))?;
        if session.location_id != location_id {
            eprintln!(
                "⚠ session {sid} belongs to location {} ({}), not {location_id}",
                session.location_id, session.name,
            );
        }
    }

    let now = now_secs();
    let start_time = match hours_ago {
        Some(h) => now.saturating_sub((h * 3600.0).round() as u64),
        None => now,
    };

    println!(
        "{} open sign-in period:\n  person   {} ({} {})\n  location {} ({})\n  session  {}\n  start    {}",
        if dry_run {
            "[dry-run] would create"
        } else {
            "creating"
        },
        person.id,
        person.first_name,
        person.last_name,
        location.id,
        location.name,
        session_id.unwrap_or("-"),
        fmt_ts(start_time),
    );

    if dry_run {
        println!("\ndry-run: nothing written. Re-run with --dry-run false to apply.");
        return Ok(());
    }

    let period = db
        .start_period_for_person_location(person_id, location_id, session_id, Some(start_time))
        .await?;
    println!("\ncreated period {}", period.id);
    Ok(())
}

/// Force a key-enrolled session into the state reactivation expects, for exercising
/// bringing a kiosk back on the set-up page without waiting two weeks for a real kiosk
/// to lapse. Opens its own DB handler in `read_only = dry_run` mode, so a dry run
/// cannot write even if a bug tried to; the writes themselves are also skipped while
/// dry-run.
async fn run_session_edit(
    db_prefix: &str,
    id: &str,
    require_reactivation: bool,
    dry_run: bool,
) -> Result<()> {
    if !require_reactivation {
        return Err(anyhow!(
            "nothing to do: pass --require-reactivation (the only edit `session edit` supports today)"
        ));
    }

    let db = AuditingHandler::new(dynamodb::Handler::new(db_prefix, dry_run).await);

    let session = db
        .get_sessions(&[id])
        .await?
        .into_iter()
        .next()
        .flatten()
        .ok_or_else(|| anyhow!("no session with id {id}"))?;

    // Mirror reactivation's own preconditions so a failure here reads the same way it
    // would from the admin UI, rather than surfacing as a raw DynamoDB
    // conditional-check failure out of `ExtendKey`.
    if !session.active {
        return Err(anyhow!("session {id} has been deleted"));
    }
    if session.key_released_at.is_some() {
        return Err(anyhow!(
            "session {id}'s key was already released (its device was re-enrolled as another session) — it can't be reactivated"
        ));
    }
    let Some(fingerprint) = session.key_fingerprint.clone() else {
        return Err(anyhow!(
            "session {id} has no enrolled key — it can't be reactivated"
        ));
    };
    // The public key is on the key's row, which binds it to this session.
    let public_key = db
        .get_kiosk_key(&fingerprint)
        .await?
        .filter(|row| row.session_id.as_deref() == Some(id))
        .and_then(|row| row.public_key)
        .ok_or_else(|| {
            anyhow!(
                "key {fingerprint} has no kiosk_key row bound to session {id} — run `cli kiosk-key reconcile` first"
            )
        })?;

    let now = now_secs();
    // now - 1 rather than now: `key_expired` treats `now >= exp` as expired, but a
    // strictly-past timestamp reads unambiguously as "already expired" in output.
    let key_expires_at = now.saturating_sub(1);
    let request_expires_at = now + seslogin::session_key::PENDING_ENROLLMENT_TTL_S;

    println!(
        "{} session {} ({}) reactivatable:\n  key_expires_at    {} (was {})\n  set-up request    fingerprint {}, expires {}",
        if dry_run {
            "[dry-run] would make"
        } else {
            "making"
        },
        session.id,
        session.name,
        fmt_ts(key_expires_at),
        session
            .key_expires_at
            .map(fmt_ts)
            .unwrap_or_else(|| "never set".to_string()),
        fingerprint,
        fmt_ts(request_expires_at),
    );

    if dry_run {
        println!("\ndry-run: nothing written. Re-run with --dry-run false to apply.");
        return Ok(());
    }

    db.update_session(
        id,
        SessionUpdateShape::ExtendKey {
            expires_at: key_expires_at,
            fingerprint: &fingerprint,
        },
    )
    .await?;
    // The request a kiosk on its QR screen records (`submitEnrollmentKey`), which is
    // what the set-up page reads to offer bringing the kiosk back.
    db.record_kiosk_key_request(&fingerprint, &public_key, now, request_expires_at)
        .await?;

    println!("\ndone — session {id} should now show as reactivatable in the admin kiosk list.");
    Ok(())
}

/// Create a category. Opens its own DB handler in `read_only = dry_run` mode, so a
/// dry run cannot write even if a bug tried to; the write itself is also skipped
/// while dry-run.
async fn run_category_create(
    db_prefix: &str,
    id: Option<&str>,
    name: &str,
    is_virtual: bool,
    nitc_group_id: Option<&str>,
    nitc_participant_type: Option<&str>,
    dry_run: bool,
) -> Result<()> {
    let db = AuditingHandler::new(dynamodb::Handler::new(db_prefix, dry_run).await);

    // Mirror `createCategory`'s implicit expectation (a category can only point at a
    // group that exists) so a typo'd group ID is caught here rather than silently
    // stored and only surfacing later when something tries to resolve it.
    if let Some(gid) = nitc_group_id
        && db.get_nitc_group(gid).await?.is_none()
    {
        return Err(anyhow!("no NITC group with id {gid}"));
    }

    println!(
        "{} category {} {name:?}: virtual={is_virtual} nitc_group={} nitc_participant_type={}",
        if dry_run {
            "[dry-run] would create"
        } else {
            "creating"
        },
        id.unwrap_or("<auto>"),
        nitc_group_id.unwrap_or("-"),
        nitc_participant_type.unwrap_or("-"),
    );

    if dry_run {
        return Ok(());
    }

    let category = db
        .create_category(
            id,
            name,
            is_virtual,
            nitc_group_id,
            nitc_participant_type,
            &CategoryDisplay::default(),
        )
        .await?;
    println!("created category {}", category.id);
    Ok(())
}

/// Edit a category. Only the fields passed as `Some`/`true` change; everything else
/// keeps its current value, read back first since `update_category` (like the admin
/// edit form) replaces the whole record. Opens its own DB handler in
/// `read_only = dry_run` mode; the write itself is also skipped while dry-run.
#[allow(clippy::too_many_arguments)]
async fn run_category_edit(
    db_prefix: &str,
    id: &str,
    name: Option<String>,
    enabled: Option<bool>,
    is_virtual: Option<bool>,
    nitc_group: Option<String>,
    clear_nitc_group: bool,
    nitc_participant_type: Option<String>,
    clear_nitc_participant_type: bool,
    dry_run: bool,
) -> Result<()> {
    let db = AuditingHandler::new(dynamodb::Handler::new(db_prefix, dry_run).await);

    let current = db
        .get_categories(&[id])
        .await?
        .into_iter()
        .next()
        .flatten()
        .ok_or_else(|| anyhow!("no category with id {id}"))?;

    let new_name = name.unwrap_or_else(|| current.name.clone());
    let new_enabled = enabled.unwrap_or(current.enabled);
    let new_is_virtual = is_virtual.unwrap_or(current.is_virtual);
    let new_nitc_group_id = if clear_nitc_group {
        None
    } else {
        nitc_group.or_else(|| current.nitc_group_id.clone())
    };
    let new_nitc_participant_type = if clear_nitc_participant_type {
        None
    } else {
        nitc_participant_type.or_else(|| current.nitc_participant_type.clone())
    };

    if let Some(gid) = &new_nitc_group_id
        && db.get_nitc_group(gid).await?.is_none()
    {
        return Err(anyhow!("no NITC group with id {gid}"));
    }

    println!(
        "{} category {id}:",
        if dry_run {
            "[dry-run] would update"
        } else {
            "updating"
        },
    );
    println!("  name                   {} -> {}", current.name, new_name);
    println!(
        "  enabled                {} -> {}",
        bool_str(current.enabled),
        bool_str(new_enabled),
    );
    println!(
        "  is_virtual             {} -> {}",
        bool_str(current.is_virtual),
        bool_str(new_is_virtual),
    );
    println!(
        "  nitc_group_id          {} -> {}",
        opt_str(&current.nitc_group_id),
        new_nitc_group_id.as_deref().unwrap_or("-"),
    );
    println!(
        "  nitc_participant_type  {} -> {}",
        opt_str(&current.nitc_participant_type),
        new_nitc_participant_type.as_deref().unwrap_or("-"),
    );

    if dry_run {
        return Ok(());
    }

    db.update_category(
        id,
        &new_name,
        new_enabled,
        new_is_virtual,
        new_nitc_group_id.as_deref(),
        new_nitc_participant_type.as_deref(),
        // The display metadata has no flags here, so it keeps what is stored.
        &current.display(),
    )
    .await?;
    println!("updated category {id}");
    Ok(())
}

/// Create an NITC group. Opens its own DB handler in `read_only = dry_run` mode, so
/// a dry run cannot write even if a bug tried to; the write itself is also skipped
/// while dry-run.
async fn run_nitc_group_create(
    db_prefix: &str,
    id: Option<&str>,
    nitc_type: &str,
    tags: &[i32],
    dry_run: bool,
) -> Result<()> {
    let db = AuditingHandler::new(dynamodb::Handler::new(db_prefix, dry_run).await);

    println!(
        "{} NITC group {}: type={nitc_type:?} tags={tags:?}",
        if dry_run {
            "[dry-run] would create"
        } else {
            "creating"
        },
        id.unwrap_or("<auto>"),
    );

    if dry_run {
        return Ok(());
    }

    let group = db.create_nitc_group(id, nitc_type, tags).await?;
    println!("created NITC group {}", group.id);
    Ok(())
}

/// Edit an NITC group's type and/or tags. `update_nitc_group` replaces the whole
/// tag list, so an omitted `--tag` (and no `--clear-tags`) reads the current group
/// back first and resends its existing tags unchanged. Opens its own DB handler in
/// `read_only = dry_run` mode; the write itself is also skipped while dry-run.
async fn run_nitc_group_edit(
    db_prefix: &str,
    id: &str,
    nitc_type: Option<&str>,
    tags: &[i32],
    clear_tags: bool,
    dry_run: bool,
) -> Result<()> {
    let db = AuditingHandler::new(dynamodb::Handler::new(db_prefix, dry_run).await);

    let current = db
        .get_nitc_group(id)
        .await?
        .ok_or_else(|| anyhow!("no NITC group with id {id}"))?;

    let new_type = nitc_type.unwrap_or(&current.nitc_type).to_string();
    let new_tags: Vec<i32> = if clear_tags {
        Vec::new()
    } else if !tags.is_empty() {
        tags.to_vec()
    } else {
        current.nitc_tag_ids.clone()
    };

    println!(
        "{} NITC group {id}:",
        if dry_run {
            "[dry-run] would update"
        } else {
            "updating"
        },
    );
    println!("  nitc_type  {} -> {}", current.nitc_type, new_type);
    println!("  tags       {:?} -> {:?}", current.nitc_tag_ids, new_tags);

    if dry_run {
        return Ok(());
    }

    db.update_nitc_group(id, &new_type, &new_tags).await?;
    println!("updated NITC group {id}");
    Ok(())
}

/// Delete an NITC group. Opens its own DB handler in `read_only = dry_run` mode; the
/// write itself is also skipped while dry-run.
async fn run_nitc_group_delete(db_prefix: &str, id: &str, dry_run: bool) -> Result<()> {
    let db = AuditingHandler::new(dynamodb::Handler::new(db_prefix, dry_run).await);

    let group = db
        .get_nitc_group(id)
        .await?
        .ok_or_else(|| anyhow!("no NITC group with id {id}"))?;

    // delete_nitc_group is a hard delete with no check for categories still
    // pointing at it (the admin UI has the same gap) — warn rather than block.
    let referencing: Vec<String> = db
        .list_categories()
        .await?
        .into_iter()
        .filter(|c| c.nitc_group_id.as_deref() == Some(id))
        .map(|c| c.id)
        .collect();
    if !referencing.is_empty() {
        eprintln!(
            "⚠ {} categor{} still reference this group: {}",
            referencing.len(),
            if referencing.len() == 1 { "y" } else { "ies" },
            referencing.join(", "),
        );
    }

    println!(
        "{} NITC group {id} (type={})",
        if dry_run {
            "[dry-run] would delete"
        } else {
            "deleting"
        },
        group.nitc_type,
    );

    if dry_run {
        return Ok(());
    }

    db.delete_nitc_group(id).await?;
    println!("deleted NITC group {id}");
    Ok(())
}

/// List live SES reference data (NITC types/tags, participant types). Self-contained:
/// no DB, just the SES API client built from env vars.
async fn run_ses(cmd: &SesCmd) -> Result<()> {
    let client = ses_client()?;
    match cmd {
        SesCmd::NitcTypes => {
            let mut types = client.fetch_nonincident_types().await?;
            types.sort();
            for t in types {
                println!("{t}");
            }
        }
        SesCmd::ParticipantTypes => {
            let mut types = client.fetch_participant_types().await?;
            types.sort();
            for t in types {
                println!("{t}");
            }
        }
        SesCmd::NitcTags => {
            let tags = client.fetch_nonincident_tags_cached().await?;
            let mut tags: Vec<_> = tags.values().collect();
            tags.sort_by_key(|t| t.id);
            let rows: Vec<Vec<String>> = tags
                .iter()
                .map(|t| {
                    vec![
                        t.id.to_string(),
                        t.name.clone(),
                        t.primary_activity_name.clone(),
                    ]
                })
                .collect();
            print_table(&["id", "name", "primary_activity"], &rows);
        }
    }
    Ok(())
}

/// Build an SES API client from env vars, same defaults as the GraphQL resolvers'
/// own `make_ses_client` (see `graphql/ses_reference.rs`).
fn ses_client() -> Result<ses_api::SesClient> {
    let base_url =
        std::env::var("SES_API_BASE_URL").map_err(|_| anyhow!("SES_API_BASE_URL is required"))?;
    let api_key = std::env::var("SES_API_KEY").map_err(|_| anyhow!("SES_API_KEY is required"))?;
    let page_limit = std::env::var("SES_PAGE_LIMIT")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(500);
    let max_retries = std::env::var("SES_SYNC_MAX_RETRIES")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(3);
    ses_api::SesClient::new(base_url, api_key, page_limit, max_retries)
}

/// Fetch records by ID, warning (to stderr) about any IDs that weren't found.
async fn fetch_present<T, F, Fut>(ids: &[String], f: F) -> Result<Vec<T>>
where
    F: Fn(Vec<String>) -> Fut,
    Fut: std::future::Future<Output = Result<Vec<Option<T>>>>,
{
    if ids.is_empty() {
        return Err(anyhow!("expected at least one id"));
    }
    // Dedup for the batch call (BatchGetItem rejects duplicate keys).
    let deduped: Vec<String> = unique_refs(ids)
        .into_iter()
        .map(|s| s.to_string())
        .collect();
    let results = f(deduped.clone()).await?;
    let mut out = Vec::new();
    for (id, r) in deduped.iter().zip(results) {
        match r {
            Some(v) => out.push(v),
            None => eprintln!("not found: {}", id),
        }
    }
    Ok(out)
}

async fn run(db: &impl Handler, object: Object) -> Result<()> {
    match object {
        Object::Person { cmd } => match cmd {
            PersonCmd::Get { ids } => {
                let persons =
                    fetch_present(&ids, |ids| async move { Ok(db.get_persons(&ids).await?) })
                        .await?;
                show_persons(db, &persons).await;
            }
            PersonCmd::GetByRego {
                registration_number,
            } => {
                let ids = db
                    .get_person_id_by_registration_number(&registration_number)
                    .await?;
                if ids.is_empty() {
                    println!("No person with registration number {registration_number}");
                } else {
                    if ids.len() > 1 {
                        println!(
                            "⚠ {} people share registration number {registration_number}",
                            ids.len()
                        );
                    }
                    println!("Resolved to ids: {}\n", ids.join(", "));
                    let persons = db.get_persons(&ids).await?;
                    show_persons(db, &persons.into_iter().flatten().collect::<Vec<_>>()).await;
                }
            }
            PersonCmd::GetBySesId { ses_api_person_id } => {
                let ids = db
                    .get_person_id_by_ses_api_person_id(&ses_api_person_id)
                    .await?;
                if ids.is_empty() {
                    println!("No person with SES API id {ses_api_person_id}");
                } else {
                    if ids.len() > 1 {
                        println!(
                            "⚠ {} people share SES API id {ses_api_person_id}",
                            ids.len()
                        );
                    }
                    println!("Resolved to ids: {}\n", ids.join(", "));
                    let persons = db.get_persons(&ids).await?;
                    show_persons(db, &persons.into_iter().flatten().collect::<Vec<_>>()).await;
                }
            }
            PersonCmd::List {
                location,
                include_deleted,
                include_secondary,
            } => {
                let mut people = if include_secondary {
                    db.list_members_for_location(&location, !include_deleted)
                        .await?
                } else {
                    db.list_people_for_location(&location, !include_deleted)
                        .await?
                };
                people.sort_by(|a, b| a.last_name.cmp(&b.last_name));
                let rows: Vec<Vec<String>> = people
                    .iter()
                    .map(|p| {
                        vec![
                            p.id.clone(),
                            opt_str(&p.registration_number),
                            p.first_name.clone(),
                            p.last_name.clone(),
                            if p.deleted.is_some() { "yes" } else { "" }.to_string(),
                            if p.missing_since.is_some() { "yes" } else { "" }.to_string(),
                        ]
                    })
                    .collect();
                print_table(
                    &["id", "rego", "first", "last", "deleted", "missing"],
                    &rows,
                );
            }
            PersonCmd::ListActive {
                location,
                days,
                unsynced,
                last_ever,
                include_deleted,
                csv,
            } => {
                list_active_people(
                    db,
                    location.as_deref(),
                    days,
                    unsynced,
                    last_ever,
                    include_deleted,
                    csv,
                )
                .await?;
            }
            PersonCmd::ClearBadges { .. } => {
                unreachable!("clear-badges is handled before the read-only DB is opened")
            }
            // Handled in `main` before the shared read-only DB is opened.
            PersonCmd::StampEmailKeys => {
                unreachable!("stamp-email-keys is handled before the read-only DB is opened")
            }
        },

        Object::Location { cmd } => match cmd {
            LocationCmd::Get { ids } => {
                let locs =
                    fetch_present(&ids, |ids| async move { Ok(db.get_locations(&ids).await?) })
                        .await?;
                show_locations(db, &locs).await;
            }
            LocationCmd::List { all } => {
                let filter = if all {
                    ListLocationsFilter::All
                } else {
                    ListLocationsFilter::EnabledOnly
                };
                let mut locs = db.list_locations(filter).await?;
                locs.sort_by(|a, b| a.name.cmp(&b.name));
                let rows: Vec<Vec<String>> = locs
                    .iter()
                    .map(|l| {
                        vec![
                            l.id.clone(),
                            l.name.clone(),
                            bool_str(l.enabled),
                            opt_str(&l.ses_api_headquarters_id),
                            l.last_successful_member_sync
                                .map(relative)
                                .unwrap_or_else(|| "-".to_string()),
                        ]
                    })
                    .collect();
                print_table(&["id", "name", "enabled", "ses_hq_id", "last_sync"], &rows);
            }
            LocationCmd::ListActive { days, session_days } => {
                list_active_locations(db, days, session_days).await?;
            }
        },

        Object::Session { cmd } => match cmd {
            SessionCmd::Get { ids } => {
                let sessions =
                    fetch_present(&ids, |ids| async move { Ok(db.get_sessions(&ids).await?) })
                        .await?;
                show_sessions(db, &sessions).await;
            }
            SessionCmd::List { location } => {
                let sessions = list_sessions(db, location).await?;
                let loc_ids: Vec<String> = sessions.iter().map(|s| s.location_id.clone()).collect();
                let locs = location_names(db, &loc_ids).await;
                let now = now_secs();
                let rows: Vec<Vec<String>> = sessions
                    .iter()
                    .map(|s| {
                        vec![
                            s.id.clone(),
                            s.name.clone(),
                            locs.get(&s.location_id)
                                .cloned()
                                .unwrap_or_else(|| s.location_id.clone()),
                            // Retired kiosks stay listed (their device was enrolled as
                            // another kiosk), so say which rows are still working.
                            if s.is_live() { "live" } else { "replaced" }.to_string(),
                            session_auth_method(s, now),
                            opt_str(&s.client_version),
                            s.last_contact
                                .map(relative)
                                .unwrap_or_else(|| "never".to_string()),
                        ]
                    })
                    .collect();
                print_table(
                    &[
                        "id",
                        "name",
                        "location",
                        "state",
                        "auth",
                        "client_version",
                        "last_contact",
                    ],
                    &rows,
                );
            }
            SessionCmd::ListActive { minutes, location } => {
                let now = now_secs();
                let cutoff = now.saturating_sub(minutes * 60);
                let mut sessions = list_sessions(db, location).await?;
                // list_sessions sorts by last_contact descending; keep only working
                // kiosks that have checked in within the window (a kiosk retired by a
                // re-enrollment keeps its last contact time, but isn't one).
                sessions.retain(|s| s.is_live() && s.last_contact.is_some_and(|t| t >= cutoff));

                let loc_ids: Vec<String> = sessions.iter().map(|s| s.location_id.clone()).collect();
                let locs = location_names(db, &loc_ids).await;
                let rows: Vec<Vec<String>> = sessions
                    .iter()
                    .map(|s| {
                        vec![
                            s.id.clone(),
                            locs.get(&s.location_id)
                                .cloned()
                                .unwrap_or_else(|| s.location_id.clone()),
                            s.name.clone(),
                            session_auth_method(s, now),
                            opt_str(&s.client_version),
                            s.last_contact
                                .map(relative)
                                .unwrap_or_else(|| "never".to_string()),
                        ]
                    })
                    .collect();
                println!("Kiosks active in the last {} minute(s):\n", minutes);
                print_table(
                    &[
                        "id",
                        "location",
                        "kiosk",
                        "auth",
                        "client_version",
                        "last_contact",
                    ],
                    &rows,
                );
            }
            // Handled in `main` before the shared read-only DB is opened.
            SessionCmd::SetConfigKey { .. } => {
                unreachable!("set-config-key is handled before the read-only DB is opened")
            }
            // Handled in `main` before the shared read-only DB is opened.
            SessionCmd::Edit { .. } => {
                unreachable!("edit is handled before the read-only DB is opened")
            }
            // Handled in `main` before the shared read-only DB is opened.
            SessionCmd::RetireStale { .. } => {
                unreachable!("retire-stale is handled before the read-only DB is opened")
            }
            SessionCmd::RemovePublicKeys => {
                unreachable!("remove-public-keys is handled before the read-only DB is opened")
            }
        },

        Object::Period { cmd } => match cmd {
            PeriodCmd::Get { ids } => {
                let periods =
                    fetch_present(&ids, |ids| async move { Ok(db.get_periods(&ids).await?) })
                        .await?;
                show_periods(db, &periods).await;
            }
            PeriodCmd::List {
                location,
                minutes,
                active,
            } => {
                let now = now_secs();
                let cutoff = now.saturating_sub(minutes * 60);
                let periods = db
                    .list_periods_for_location(
                        &location,
                        active,
                        Some((cutoff, now)),
                        None,
                        ListPeriodsPage {
                            after: None,
                            before: None,
                            limit: 1000,
                            descending: true,
                        },
                    )
                    .await?;
                print_period_table(db, &periods).await;
            }
            PeriodCmd::ListRecent { minutes } => {
                let now = now_secs();
                let cutoff = now.saturating_sub(minutes * 60);
                let locations = db.list_locations(ListLocationsFilter::EnabledOnly).await?;
                for loc in &locations {
                    let periods = db
                        .list_periods_for_location(
                            &loc.id,
                            false,
                            Some((cutoff, now)),
                            None,
                            ListPeriodsPage {
                                after: None,
                                before: None,
                                limit: 5,
                                descending: true,
                            },
                        )
                        .await?;
                    if periods.is_empty() {
                        continue;
                    }
                    println!("\n{}", loc.name);
                    print_period_table(db, &periods).await;
                }
            }
            PeriodCmd::ListForPerson { person } => {
                let periods = db
                    .list_periods_for_person(
                        &person,
                        None,
                        None,
                        None,
                        ListPeriodsPage {
                            after: None,
                            before: None,
                            limit: 1000,
                            descending: true,
                        },
                    )
                    .await?;
                print_period_table(db, &periods).await;
            }
            PeriodCmd::ListForNitcEvent { event } => {
                let ids = db.list_period_ids_for_nitc_event(&event).await?;
                let periods: Vec<Period> =
                    db.get_periods(&ids).await?.into_iter().flatten().collect();
                print_period_table(db, &periods).await;
            }
            PeriodCmd::ExportCsv => {
                export_periods_csv(db).await?;
            }
            // Handled in `main` before the shared read-only DB is opened.
            PeriodCmd::CreateSignin { .. } => {
                unreachable!("create-signin is handled before the read-only DB is opened")
            }
        },

        Object::Category { cmd } => match cmd {
            CategoryCmd::Get { ids } => {
                let cats = fetch_present(
                    &ids,
                    |ids| async move { Ok(db.get_categories(&ids).await?) },
                )
                .await?;
                show_categories(db, &cats).await;
            }
            CategoryCmd::List => {
                let mut cats = db.list_categories().await?;
                cats.sort_by(|a, b| a.name.cmp(&b.name));
                let rows: Vec<Vec<String>> = cats
                    .iter()
                    .map(|c| {
                        vec![
                            c.id.clone(),
                            c.name.clone(),
                            bool_str(c.enabled),
                            opt_str(&c.nitc_group_id),
                        ]
                    })
                    .collect();
                print_table(&["id", "name", "enabled", "nitc_group_id"], &rows);
            }
            // Handled in `main` before the shared read-only DB is opened.
            CategoryCmd::Create { .. } | CategoryCmd::Edit { .. } => {
                unreachable!("category create/edit is handled before the read-only DB is opened")
            }
        },

        Object::User { cmd } => match cmd {
            UserCmd::Get { ids } => {
                let users =
                    fetch_present(&ids, |ids| async move { Ok(db.get_users(&ids).await?) }).await?;
                show_users(db, &users).await;
            }
            UserCmd::GetByEmail { email } => {
                let ids = db.get_user_id_by_email(&email).await?;
                if ids.is_empty() {
                    println!("No user with email {email}");
                } else {
                    if ids.len() > 1 {
                        println!("⚠ {} users share email {email}", ids.len());
                    }
                    println!("Resolved to ids: {}\n", ids.join(", "));
                    let users = db.get_users(&ids).await?;
                    show_users(db, &users.into_iter().flatten().collect::<Vec<_>>()).await;
                }
            }
            UserCmd::List => {
                let mut users = db.list_users().await?;
                users.sort_by(|a, b| a.email.cmp(&b.email));
                let rows: Vec<Vec<String>> = users
                    .iter()
                    .map(|u| {
                        vec![
                            u.id.clone(),
                            u.email.clone(),
                            bool_str(u.is_super),
                            bool_str(u.enabled),
                            u.location_grants.len().to_string(),
                            u.location_read_only_grants.len().to_string(),
                        ]
                    })
                    .collect();
                print_table(
                    &[
                        "id",
                        "email",
                        "is_super",
                        "enabled",
                        "grants",
                        "read_only_grants",
                    ],
                    &rows,
                );
            }
        },

        Object::ApiToken { cmd } => match cmd {
            ApiTokenCmd::Get { ids } => {
                let mut found = Vec::new();
                for id in &ids {
                    match db.get_api_token(id).await? {
                        Some(t) => found.push(t),
                        None => eprintln!("not found: {}", id),
                    }
                }
                show_api_tokens(db, &found).await;
            }
            ApiTokenCmd::List { all } => {
                let filter = if all {
                    ListApiTokensFilter::All
                } else {
                    ListApiTokensFilter::ActiveOnly
                };
                let mut tokens = db.list_api_tokens(filter).await?;
                tokens.sort_by(|a, b| a.name.cmp(&b.name));
                let rows: Vec<Vec<String>> = tokens
                    .iter()
                    .map(|t| {
                        vec![
                            t.id.clone(),
                            t.name.clone(),
                            bool_str(t.read_only),
                            t.expires_at
                                .map(relative)
                                .unwrap_or_else(|| "-".to_string()),
                            t.last_used_at
                                .map(relative)
                                .unwrap_or_else(|| "never".to_string()),
                        ]
                    })
                    .collect();
                print_table(
                    &["id", "name", "read_only", "expires_at", "last_used_at"],
                    &rows,
                );
            }
        },

        Object::NitcGroup { cmd } => match cmd {
            NitcGroupCmd::Get { ids } => {
                let mut found = Vec::new();
                for id in &ids {
                    match db.get_nitc_group(id).await? {
                        Some(g) => found.push(g),
                        None => eprintln!("not found: {}", id),
                    }
                }
                show_nitc_groups(db, &found).await?;
            }
            NitcGroupCmd::List => {
                let groups = db.list_nitc_groups().await?;
                let rows: Vec<Vec<String>> = groups
                    .iter()
                    .map(|g| {
                        vec![
                            g.id.clone(),
                            g.nitc_type.clone(),
                            g.nitc_tag_ids.len().to_string(),
                        ]
                    })
                    .collect();
                print_table(&["id", "nitc_type", "tags"], &rows);
            }
            // Handled in `main` before the shared read-only DB is opened.
            NitcGroupCmd::Create { .. }
            | NitcGroupCmd::Edit { .. }
            | NitcGroupCmd::Delete { .. } => {
                unreachable!(
                    "nitc-group create/edit/delete is handled before the read-only DB is opened"
                )
            }
        },

        Object::NitcTag { cmd } => match cmd {
            NitcTagCmd::List => {
                let mut tags = db.list_nitc_tags().await?;
                tags.sort_by_key(|t| t.id);
                let rows: Vec<Vec<String>> = tags
                    .iter()
                    .map(|t| {
                        vec![
                            t.id.to_string(),
                            t.name.clone(),
                            t.primary_activity_name.clone(),
                        ]
                    })
                    .collect();
                print_table(&["id", "name", "primary_activity"], &rows);
            }
        },

        Object::Trophy { cmd } => match cmd {
            TrophyCmd::List { location, reigns } => {
                let holders = db.list_trophy_holders(&location).await?;
                let rows: Vec<Vec<String>> = holders
                    .iter()
                    .map(|h| {
                        vec![
                            h.trophy_id.clone(),
                            h.person_id.clone(),
                            h.value.to_string(),
                            short_ts(h.reign_started_at),
                            h.claim_period_id.clone().unwrap_or_else(|| "-".to_string()),
                            h.version.to_string(),
                        ]
                    })
                    .collect();
                print_table(
                    &[
                        "trophy",
                        "holder",
                        "value",
                        "since",
                        "claim_period",
                        "version",
                    ],
                    &rows,
                );
                for holder in &holders {
                    let history = db
                        .list_trophy_reigns(&location, &holder.trophy_id, reigns)
                        .await?;
                    if history.is_empty() {
                        continue;
                    }
                    println!("\n{} reigns:", holder.trophy_id);
                    let rows: Vec<Vec<String>> = history
                        .iter()
                        .map(|r| {
                            vec![
                                r.person_id.clone(),
                                r.value.to_string(),
                                short_ts(r.started_at),
                                short_ts(r.ended_at),
                                r.end_reason.as_str().to_string(),
                                r.ended_by_person_id
                                    .clone()
                                    .unwrap_or_else(|| "-".to_string()),
                            ]
                        })
                        .collect();
                    print_table(
                        &["person", "value", "started", "ended", "reason", "taken_by"],
                        &rows,
                    );
                }
            }
        },

        Object::NitcEvent { cmd } => match cmd {
            NitcEventCmd::Get { ids } => {
                // Results are positionally aligned with the requested ids, so a missing
                // event is identified directly rather than by diffing the two lists.
                let mut events = Vec::new();
                for (id, found) in ids.iter().zip(db.get_nitc_events_by_ids(&ids).await?) {
                    match found {
                        Some(event) => events.push(event),
                        None => eprintln!("not found: {}", id),
                    }
                }
                show_nitc_events(db, &events).await;
            }
            NitcEventCmd::ForDay {
                location,
                group,
                date,
            } => {
                let events = db.list_nitc_events_for_day(&location, &group, date).await?;
                if events.is_empty() {
                    println!("No NITC event for location {location}, group {group}, date {date}");
                } else {
                    if events.len() > 1 {
                        eprintln!(
                            "WARNING: {} NITC events found for location {location}, group {group}, date {date} (expected at most 1 — data integrity issue)",
                            events.len()
                        );
                    }
                    show_nitc_events(db, &events).await;
                }
            }
            NitcEventCmd::ForLocation { location } => {
                let mut events = db.list_nitc_events_for_location(&location).await?;
                events.sort_by(|a, b| {
                    a.event_date
                        .cmp(&b.event_date)
                        .then_with(|| a.nitc_group_id.cmp(&b.nitc_group_id))
                });
                let rows: Vec<Vec<String>> = events
                    .iter()
                    .map(|e| {
                        vec![
                            e.id.clone(),
                            e.event_date.to_string(),
                            e.nitc_group_id.clone(),
                            opt_num(e.ses_api_nitc_id.map(|v| v as u64)),
                            e.version.to_string(),
                            opt_num(e.synced_version),
                        ]
                    })
                    .collect();
                print_table(
                    &["id", "date", "group", "ses_nitc_id", "version", "synced"],
                    &rows,
                );
            }
        },

        Object::ActivitySummary { cmd } => match cmd {
            ActivitySummaryCmd::List => {
                list_activity_summary_subscriptions(db).await?;
            }
        },

        Object::Scan {
            table,
            limit,
            max_pages,
        } => {
            run_scan(db, table, limit, max_pages).await?;
        }

        // Handled in `main` before the shared read-only DB is opened.
        Object::KioskKey { .. } => {
            unreachable!("kiosk-key reconcile is handled before the read-only DB is opened")
        }
        Object::Id { .. } => unreachable!("id is handled before DB setup"),
        Object::Ses { .. } => unreachable!("ses is handled before DB setup"),
        // Handled in `main` before the shared read-only DB is opened.
        Object::PeriodLink { .. } => {
            unreachable!("period-link is handled before the read-only DB is opened")
        }
    }
    Ok(())
}

/// List the users who would receive a daily activity-summary email and the units
/// they're subscribed to, mirroring the recipient logic in
/// `activity_summary::run`: the user must be enabled and have at least one
/// `email_config` entry whose value is an object containing a `daily` key.
async fn list_activity_summary_subscriptions(db: &impl Handler) -> Result<()> {
    let mut users = db.list_users().await?;
    users.sort_by(|a, b| a.email.cmp(&b.email));

    // Build subscription lists, dropping users with none.
    let subscriptions: Vec<(String, Vec<String>)> = users
        .iter()
        .filter(|u| u.enabled)
        .filter_map(|u| {
            let loc_ids: Vec<String> = u
                .email_config
                .iter()
                .filter_map(|(loc_id, val)| {
                    val.as_object()
                        .filter(|m| m.contains_key("daily"))
                        .map(|_| loc_id.clone())
                })
                .collect();
            (!loc_ids.is_empty()).then(|| (u.email.clone(), loc_ids))
        })
        .collect();

    // Resolve all referenced location IDs to names in one batch.
    let all_loc_ids: Vec<String> = subscriptions
        .iter()
        .flat_map(|(_, ids)| ids.clone())
        .collect();
    let locs = location_names(db, &all_loc_ids).await;

    // One row per subscription; the email is shown only on a user's first row.
    let mut rows: Vec<Vec<String>> = Vec::new();
    for (email, loc_ids) in &subscriptions {
        let mut names: Vec<String> = loc_ids
            .iter()
            .map(|id| locs.get(id).cloned().unwrap_or_else(|| id.clone()))
            .collect();
        names.sort();
        for (i, name) in names.into_iter().enumerate() {
            let email_cell = if i == 0 { email.clone() } else { String::new() };
            rows.push(vec![email_cell, name]);
        }
    }

    print_table(&["email", "unit"], &rows);
    Ok(())
}

/// The state of a kiosk's enrolled key. Every kiosk signs its requests with a device
/// key; `none` is a session with no key that was never released — a leftover from the
/// removed setup-code enrolment, which nothing can authenticate as.
/// A retired session reads as `retired`: retirement stripped whatever key it had.
fn session_auth_method(s: &Session, now: u64) -> String {
    if s.retired_at.is_some() {
        "retired"
    } else if s.key_fingerprint.is_some() {
        if s.key_expires_at.is_some_and(|t| t < now) {
            "key (expired)"
        } else {
            "key"
        }
    } else if s.key_released_at.is_some() {
        "key (released)"
    } else {
        "none"
    }
    .to_string()
}

/// List sessions for one location, or across all enabled locations when `None`.
async fn list_sessions(db: &impl Handler, location: Option<String>) -> Result<Vec<Session>> {
    match location {
        Some(loc) => Ok(db.list_sessions(ListSessionsQuery::ByLocation(loc)).await?),
        None => {
            let locations = db.list_locations(ListLocationsFilter::EnabledOnly).await?;
            let mut all = Vec::new();
            for loc in &locations {
                all.extend(
                    db.list_sessions(ListSessionsQuery::ByLocation(loc.id.clone()))
                        .await?,
                );
            }
            all.sort_by_key(|s| s.last_contact.map(std::cmp::Reverse));
            Ok(all)
        }
    }
}

async fn print_period_table(db: &impl Handler, periods: &[Period]) {
    let person_ids: Vec<String> = periods.iter().filter_map(|p| p.person_id.clone()).collect();
    let person_map = person_names(db, &person_ids).await;
    let cat_ids: Vec<String> = periods
        .iter()
        .filter_map(|p| p.category_id.clone())
        .collect();
    let cat_map = category_names(db, &cat_ids).await;

    let rows: Vec<Vec<String>> = periods
        .iter()
        .map(|p| {
            vec![
                p.id.clone(),
                match &p.person_id {
                    Some(pid) => person_map.get(pid).cloned().unwrap_or_else(|| pid.clone()),
                    None => format!("GUEST {}", p.guest_name.as_deref().unwrap_or("")),
                },
                relative(p.start_time),
                p.end_time
                    .map(relative)
                    .unwrap_or_else(|| "active".to_string()),
                p.category_id
                    .as_ref()
                    .map(|c| cat_map.get(c).cloned().unwrap_or_else(|| c.clone()))
                    .unwrap_or_else(|| "-".to_string()),
            ]
        })
        .collect();
    print_table(&["id", "person", "start", "end", "category"], &rows);
}

/// Quote a CSV field only if it needs it (contains a comma, quote, or newline),
/// doubling any embedded quotes per RFC 4180.
fn csv_field(s: &str) -> String {
    if s.contains(',') || s.contains('"') || s.contains('\n') || s.contains('\r') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// RFC 3339 rendering of an epoch-seconds timestamp, for machine-readable CSV output
/// (unlike `fmt_ts`, which is tuned for a human reading a terminal).
fn iso_ts(epoch_secs: u64) -> String {
    DateTime::from_timestamp(epoch_secs as i64, 0)
        .map(|dt| dt.to_rfc3339())
        .unwrap_or_else(|| epoch_secs.to_string())
}

/// Read period IDs from stdin (one per line) and write a CSV to stdout, resolving
/// whatever person/location/category references still exist and leaving the rest
/// blank — the point is to audit periods whose references are known to be broken,
/// so a lookup miss is the expected case, not a failure.
async fn export_periods_csv(db: &impl Handler) -> Result<()> {
    let stdin = std::io::stdin();
    let mut ids = Vec::new();
    for line in stdin.lock().lines() {
        let line = line?;
        let id = line.trim();
        if id.is_empty() || id.starts_with('#') {
            continue;
        }
        ids.push(id.to_string());
    }
    if ids.is_empty() {
        return Err(anyhow!("no period ids on stdin"));
    }

    // Dedup for the batch call (BatchGetItem rejects duplicate keys within a chunk);
    // the output below still has one row per input line, in input order.
    let unique: Vec<String> = unique_refs(&ids).into_iter().map(str::to_string).collect();
    let fetched = db.get_periods(&unique).await?;
    let by_id: HashMap<&str, &Period> = unique
        .iter()
        .zip(fetched.iter())
        .filter_map(|(id, p)| p.as_ref().map(|p| (id.as_str(), p)))
        .collect();

    let periods: Vec<&Period> = ids
        .iter()
        .filter_map(|id| match by_id.get(id.as_str()) {
            Some(p) => Some(*p),
            None => {
                eprintln!("not found: {id}");
                None
            }
        })
        .collect();

    let person_ids: Vec<String> = periods.iter().filter_map(|p| p.person_id.clone()).collect();
    let person_map = person_names(db, &person_ids).await;
    let loc_ids: Vec<String> = periods.iter().map(|p| p.location_id.clone()).collect();
    let locs = location_names(db, &loc_ids).await;
    let cat_ids: Vec<String> = periods
        .iter()
        .filter_map(|p| p.category_id.clone())
        .collect();
    let cat_map = category_names(db, &cat_ids).await;

    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    writeln!(
        out,
        "period_id,person_name,start_time,end_time,location_id,location_name,category_id,category_name"
    )?;
    for p in &periods {
        let person_name = match &p.person_id {
            Some(pid) => person_map.get(pid).cloned().unwrap_or_else(|| pid.clone()),
            None => format!("GUEST {}", p.guest_name.as_deref().unwrap_or("")),
        };
        let start_time = iso_ts(p.start_time);
        let end_time = p
            .end_time
            .map(iso_ts)
            .unwrap_or_else(|| "active".to_string());
        let location_name = locs.get(&p.location_id).cloned().unwrap_or_default();
        let (category_id, category_name) = match &p.category_id {
            Some(c) => (c.clone(), cat_map.get(c).cloned().unwrap_or_default()),
            None => (String::new(), String::new()),
        };
        writeln!(
            out,
            "{},{},{},{},{},{},{},{}",
            csv_field(&p.id),
            csv_field(&person_name),
            csv_field(&start_time),
            csv_field(&end_time),
            csv_field(&p.location_id),
            csv_field(&location_name),
            csv_field(&category_id),
            csv_field(&category_name),
        )?;
    }
    Ok(())
}

/// Page through every period for a location within [start_ts, end_ts].
async fn fetch_all_periods(
    db: &impl Handler,
    location_id: &str,
    start_ts: u64,
    end_ts: u64,
) -> Result<Vec<Period>> {
    let mut all = Vec::new();
    let mut after = None;
    loop {
        let page = ListPeriodsPage {
            after: after.clone(),
            before: None,
            limit: 500,
            descending: false,
        };
        let batch = db
            .list_periods_for_location(location_id, false, Some((start_ts, end_ts)), None, page)
            .await?;
        let done = batch.len() < 500;
        if let Some(last) = batch.last() {
            after = Some(PeriodCursor {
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

/// Summarise enabled locations with recent activity: period count, distinct members,
/// active sessions, and synced SES members. Folded in from the old list-active-locations bin.
async fn list_active_locations(db: &impl Handler, days: u64, session_days: u64) -> Result<()> {
    let now = now_secs();
    let period_cutoff = now.saturating_sub(days * 86400);
    let session_cutoff = now.saturating_sub(session_days * 86400);

    let locations = db.list_locations(ListLocationsFilter::EnabledOnly).await?;

    struct Row {
        id: String,
        name: String,
        periods: usize,
        members: usize,
        active_sessions: usize,
        synced: usize,
        nitc_on: String,
    }
    let mut rows = Vec::new();
    let mut total_members: HashSet<String> = HashSet::new();
    let mut total_active_sessions = 0usize;
    // Synced SES members (not deleted, with an SES API ID) across every enabled
    // location — counted regardless of whether the location is shown below.
    let mut total_synced = 0usize;

    for loc in &locations {
        // Not-deleted people with an SES API ID set = synced SES members.
        let synced = db
            .list_people_for_location(&loc.id, true)
            .await?
            .iter()
            .filter(|p| p.ses_api_person_id.is_some())
            .count();
        total_synced += synced;

        let periods = fetch_all_periods(db, &loc.id, period_cutoff, now).await?;
        let distinct_members: HashSet<&str> = periods
            .iter()
            .filter_map(|p| p.person_id.as_deref())
            .collect();

        let sessions = db
            .list_sessions(ListSessionsQuery::ByLocation(loc.id.clone()))
            .await?;
        let active_sessions = sessions
            .iter()
            .filter(|s| s.is_live() && s.last_contact.is_some_and(|t| t >= session_cutoff))
            .count();

        // Skip locations with no activity at all in the window.
        if periods.is_empty() && active_sessions == 0 {
            continue;
        }

        total_members.extend(distinct_members.iter().map(|s| s.to_string()));
        total_active_sessions += active_sessions;

        // Date (YYYY-MM-DD) NITC export was turned on, blank if disabled.
        let nitc_on = loc
            .nitc_enabled
            .and_then(|ts| DateTime::from_timestamp(ts as i64, 0))
            .map(|dt| dt.with_timezone(&Local).format("%Y-%m-%d").to_string())
            .unwrap_or_default();

        rows.push(Row {
            id: loc.id.clone(),
            name: loc.name.clone(),
            periods: periods.len(),
            members: distinct_members.len(),
            active_sessions,
            synced,
            nitc_on,
        });
    }

    // Most-active locations first.
    rows.sort_by_key(|r| std::cmp::Reverse(r.periods));

    println!(
        "Locations with activity in the past {} day(s) (active session = kiosk seen within {} day(s)):\n",
        days, session_days
    );
    let table_rows: Vec<Vec<String>> = rows
        .iter()
        .map(|r| {
            vec![
                r.id.clone(),
                r.name.clone(),
                r.periods.to_string(),
                r.members.to_string(),
                r.active_sessions.to_string(),
                r.synced.to_string(),
                r.nitc_on.clone(),
            ]
        })
        .collect();
    print_table(
        &[
            "id", "name", "periods", "members", "sessions", "synced", "nitc on",
        ],
        &table_rows,
    );

    println!(
        "\n{} location(s) with activity. Distinct members with at least one period: {}. Active sessions: {}.",
        rows.len(),
        total_members.len(),
        total_active_sessions
    );
    println!(
        "Synced SES members (not deleted, SES API ID set) across all locations: {}.",
        total_synced
    );
    Ok(())
}

/// The most recent period found for a member, and where it was found.
struct LastPeriod {
    id: String,
    start_time: u64,
    end_time: Option<u64>,
    category_id: Option<String>,
    /// True when this came from the cross-location `--last-ever` fallback rather than
    /// from the location's in-window scan.
    ever: bool,
}

/// One output row: a member plus whatever activity we could find for them.
struct MemberRow {
    person: Person,
    location_id: String,
    last: Option<LastPeriod>,
    /// Whether the `--last-ever` lookup actually ran for this member, which is what
    /// separates "never had a period" from "none inside the window".
    checked_ever: bool,
    periods_in_window: usize,
}

/// List members alongside their most recent period, so a manually created member that
/// nobody actually uses shows up as a row with no activity.
///
/// Activity comes from one paged period scan per location (not one query per member),
/// grouped by person. Members with no period in the window are still listed — that row
/// is the answer the command exists to give. With `last_ever`, each of those members
/// costs one extra indexed query to resolve their true most recent period across all
/// locations.
async fn list_active_people(
    db: &impl Handler,
    location: Option<&str>,
    days: u64,
    unsynced: bool,
    last_ever: bool,
    include_deleted: bool,
    csv: bool,
) -> Result<()> {
    let now = now_secs();
    let cutoff = now.saturating_sub(days.saturating_mul(86400));

    let location_ids: Vec<String> = match location {
        Some(id) => vec![id.to_string()],
        None => db
            .list_locations(ListLocationsFilter::EnabledOnly)
            .await?
            .into_iter()
            .map(|l| l.id)
            .collect(),
    };
    let loc_names = location_names(db, &location_ids).await;

    let mut rows: Vec<MemberRow> = Vec::new();

    for loc_id in &location_ids {
        let mut people = db
            .list_people_for_location(loc_id, !include_deleted)
            .await?;
        if unsynced {
            people.retain(|p| p.ses_api_person_id.is_none());
        }
        // Nobody to report on here, so skip the (much more expensive) period scan.
        if people.is_empty() {
            continue;
        }

        let periods = fetch_all_periods(db, loc_id, cutoff, now).await?;
        // Per person: how many periods in the window, and the latest one by start time.
        let mut by_person: HashMap<&str, (usize, &Period)> = HashMap::new();
        for p in &periods {
            let Some(pid) = p.person_id.as_deref() else {
                continue;
            };
            by_person
                .entry(pid)
                .and_modify(|(n, latest)| {
                    *n += 1;
                    if p.start_time > latest.start_time {
                        *latest = p;
                    }
                })
                .or_insert((1, p));
        }

        for person in people {
            // Copy out of the borrow of `periods` before any await below.
            let (periods_in_window, in_window) = match by_person.get(person.id.as_str()) {
                Some((n, p)) => (
                    *n,
                    Some(LastPeriod {
                        id: p.id.clone(),
                        start_time: p.start_time,
                        end_time: p.end_time,
                        category_id: p.category_id.clone(),
                        ever: false,
                    }),
                ),
                None => (0, None),
            };

            let checked_ever = last_ever && in_window.is_none();
            let last = if checked_ever {
                db.list_periods_for_person(
                    &person.id,
                    None,
                    None,
                    None,
                    ListPeriodsPage {
                        after: None,
                        before: None,
                        limit: 1,
                        descending: true,
                    },
                )
                .await?
                .into_iter()
                .next()
                .map(|p| LastPeriod {
                    id: p.id,
                    start_time: p.start_time,
                    end_time: p.end_time,
                    category_id: p.category_id,
                    ever: true,
                })
            } else {
                in_window
            };

            rows.push(MemberRow {
                person,
                location_id: loc_id.clone(),
                last,
                checked_ever,
                periods_in_window,
            });
        }
    }

    // Stalest first: members with no period at all, then oldest last-period upwards —
    // the rows worth investigating land at the top.
    rows.sort_by(|a, b| {
        a.last
            .as_ref()
            .map(|l| l.start_time)
            .cmp(&b.last.as_ref().map(|l| l.start_time))
            .then_with(|| a.person.last_name.cmp(&b.person.last_name))
            .then_with(|| a.person.first_name.cmp(&b.person.first_name))
    });

    if csv {
        write_active_people_csv(db, &rows, &loc_names).await?;
        return Ok(());
    }

    let show_location = location.is_none();
    let mut headers: Vec<&str> = vec!["id"];
    if show_location {
        headers.push("location");
    }
    headers.extend([
        "rego",
        "first",
        "last",
        "synced",
        "created",
        "last period",
        "age",
        "n",
    ]);
    if include_deleted {
        headers.push("deleted");
    }

    let none_cell = format!("none in {days}d");
    let table_rows: Vec<Vec<String>> = rows
        .iter()
        .map(|r| {
            let mut cells = vec![r.person.id.clone()];
            if show_location {
                cells.push(
                    loc_names
                        .get(&r.location_id)
                        .cloned()
                        .unwrap_or_else(|| r.location_id.clone()),
                );
            }
            let (last_cell, age_cell) = match &r.last {
                Some(l) => (short_ts(l.start_time), relative(l.start_time)),
                // `checked_ever` means we actually looked across every location and
                // found nothing, which is a stronger statement than "none in the window".
                None if r.checked_ever => ("never".to_string(), "-".to_string()),
                None => (none_cell.clone(), "-".to_string()),
            };
            cells.extend([
                opt_str(&r.person.registration_number),
                r.person.first_name.clone(),
                r.person.last_name.clone(),
                if r.person.ses_api_person_id.is_some() {
                    "yes"
                } else {
                    "-"
                }
                .to_string(),
                r.person
                    .created_at
                    .map(short_date)
                    .unwrap_or_else(|| "-".to_string()),
                last_cell,
                age_cell,
                r.periods_in_window.to_string(),
            ]);
            if include_deleted {
                cells.push(
                    if r.person.deleted.is_some() {
                        "yes"
                    } else {
                        ""
                    }
                    .to_string(),
                );
            }
            cells
        })
        .collect();

    println!(
        "Members{} with their most recent period (window: past {} day(s)){}:\n",
        if unsynced {
            " with no SES API ID (created by hand)"
        } else {
            ""
        },
        days,
        if show_location {
            format!(", across {} enabled location(s)", location_ids.len())
        } else {
            String::new()
        }
    );
    print_table(&headers, &table_rows);

    let inactive = rows.iter().filter(|r| r.last.is_none()).count();
    let idle = rows.iter().filter(|r| r.periods_in_window == 0).count();
    println!(
        "\n{} member(s) listed. {} with no period in the past {} day(s) at their location.",
        rows.len(),
        idle,
        days
    );
    if last_ever {
        println!("{inactive} have never had a period at any location.");
    } else if idle > 0 {
        println!(
            "Re-run with --last-ever to resolve the true last period for those {idle} member(s)."
        );
    }
    Ok(())
}

/// CSV form of `list_active_people`. `last_period_scope` says where the date came from:
/// `window` (this location, inside the window), `ever` (the `--last-ever` cross-location
/// fallback), or `none`.
async fn write_active_people_csv(
    db: &impl Handler,
    rows: &[MemberRow],
    loc_names: &HashMap<String, String>,
) -> Result<()> {
    let cat_ids: Vec<String> = rows
        .iter()
        .filter_map(|r| r.last.as_ref().and_then(|l| l.category_id.clone()))
        .collect();
    let cat_names = category_names(db, &cat_ids).await;

    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    writeln!(
        out,
        "person_id,location_id,location_name,registration_number,first_name,last_name,synced,created_at,last_period_id,last_period_start,last_period_end,last_period_category,last_period_scope,periods_in_window"
    )?;
    for r in rows {
        let (id, start, end, category, scope) = match &r.last {
            Some(l) => (
                l.id.clone(),
                iso_ts(l.start_time),
                l.end_time
                    .map(iso_ts)
                    .unwrap_or_else(|| "active".to_string()),
                l.category_id
                    .as_ref()
                    .and_then(|c| cat_names.get(c).cloned())
                    .unwrap_or_default(),
                if l.ever { "ever" } else { "window" }.to_string(),
            ),
            None => (
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                "none".to_string(),
            ),
        };
        writeln!(
            out,
            "{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
            csv_field(&r.person.id),
            csv_field(&r.location_id),
            csv_field(
                loc_names
                    .get(&r.location_id)
                    .map(String::as_str)
                    .unwrap_or("")
            ),
            csv_field(r.person.registration_number.as_deref().unwrap_or("")),
            csv_field(&r.person.first_name),
            csv_field(&r.person.last_name),
            if r.person.ses_api_person_id.is_some() {
                "yes"
            } else {
                "no"
            },
            csv_field(&r.person.created_at.map(iso_ts).unwrap_or_default()),
            csv_field(&id),
            csv_field(&start),
            csv_field(&end),
            csv_field(&category),
            scope,
            r.periods_in_window,
        )?;
    }
    Ok(())
}

//! `cli session`: kiosks.

use anyhow::{Result, anyhow};
use clap::Subcommand;
use seslogin::audit::AuditingHandler;
use seslogin::db::{
    Handler, KioskKeyStore, ListLocationsFilter, ListSessionsQuery, LocationStore, Session,
    SessionStore, SessionUpdateShape,
};
use seslogin::dynamodb;
use seslogin::text_table::{DIVIDER, print_detail, print_table};

use super::format::{bool_str, decorate, fmt_ts, now_secs, opt_num, opt_str, opt_ts, relative};
use super::lookup::{fetch_present, location_names};

#[derive(Subcommand, Debug)]
pub(super) enum SessionCmd {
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
    /// public half moved to its `kiosk_key` row.
    /// WRITES to the `session` table — pass the global `--dry-run` to count the rows
    /// instead.
    RemovePublicKeys,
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
            offline_alert,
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
            ("offline_alert_enabled", bool_str(offline_alert.enabled)),
            (
                "offline_alert_after_secs",
                opt_num(offline_alert.after_secs),
            ),
            (
                "offline_alert_user_ids",
                if offline_alert.user_ids.is_empty() {
                    "-".to_string()
                } else {
                    offline_alert.user_ids.join(", ")
                },
            ),
            (
                "offline_alerted_last_contact",
                opt_ts(offline_alert.alerted_last_contact),
            ),
            ("version", version.to_string()),
            ("created_at", opt_ts(*created_at)),
            ("updated_at", opt_ts(*updated_at)),
        ]);
    }
}

pub(super) async fn run_session_retire_stale(
    db_prefix: &str,
    grace_days: u64,
    dry_run: bool,
) -> Result<()> {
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

pub(super) async fn run_session_set_config_key(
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

/// Force a key-enrolled session into the state reactivation expects, for exercising
/// bringing a kiosk back on the set-up page without waiting two weeks for a real kiosk
/// to lapse. Opens its own DB handler in `read_only = dry_run` mode, so a dry run
/// cannot write even if a bug tried to; the writes themselves are also skipped while
/// dry-run.
pub(super) async fn run_session_edit(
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

pub(super) async fn run(db: &impl Handler, cmd: SessionCmd) -> Result<()> {
    match cmd {
        SessionCmd::Get { ids } => {
            let sessions =
                fetch_present(&ids, |ids| async move { Ok(db.get_sessions(&ids).await?) }).await?;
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
    }
    Ok(())
}

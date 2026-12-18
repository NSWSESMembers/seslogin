//! `cli period` and `cli period-link`: attendance periods and their edit links.

use anyhow::{Result, anyhow};
use clap::Subcommand;
use seslogin::audit::AuditingHandler;
use seslogin::db::{
    Handler, ListLocationsFilter, ListPeriodsPage, LocationStore, Period, PeriodCursor,
    PeriodStore, PersonStore, SessionStore,
};
use seslogin::dynamodb;
use seslogin::text_table::{DIVIDER, print_detail, print_table};
use std::collections::HashMap;
use std::io::{BufRead, Write};

use super::format::{
    csv_field, decorate, fmt_ts, iso_ts, now_secs, opt_num, opt_str, opt_ts, relative,
};
use super::lookup::{
    category_names, fetch_present, location_names, nitc_event_dates, person_names, session_names,
    unique_refs,
};

#[derive(Subcommand, Debug)]
pub(super) enum PeriodLinkCmd {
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
pub(super) enum PeriodCmd {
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

/// Issue a period-link token. Opens a WRITABLE DB handler because issuing persists a
/// hashed record to `ephemeral_state`. The raw token is printed to stdout; a
/// human-readable summary goes to stderr.
///
/// A dry run prints no token at all: the token only works because its hash was
/// persisted, so a token issued without the write would be a link that 404s.
pub(super) async fn run_period_link(
    db_prefix: &str,
    cmd: &PeriodLinkCmd,
    dry_run: bool,
) -> Result<()> {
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
pub(super) async fn run_period_create_signin(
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
pub(super) async fn fetch_all_periods(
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

pub(super) async fn run(db: &impl Handler, cmd: PeriodCmd) -> Result<()> {
    match cmd {
        PeriodCmd::Get { ids } => {
            let periods =
                fetch_present(&ids, |ids| async move { Ok(db.get_periods(&ids).await?) }).await?;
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
            let periods: Vec<Period> = db.get_periods(&ids).await?.into_iter().flatten().collect();
            print_period_table(db, &periods).await;
        }
        PeriodCmd::ExportCsv => {
            export_periods_csv(db).await?;
        }
        // Handled in `main` before the shared read-only DB is opened.
        PeriodCmd::CreateSignin { .. } => {
            unreachable!("create-signin is handled before the read-only DB is opened")
        }
    }
    Ok(())
}

//! `cli location`: locations.

use anyhow::Result;
use chrono::{DateTime, Local};
use clap::Subcommand;
use seslogin::db::{self, Handler, ListLocationsFilter, ListSessionsQuery, Location};
use seslogin::text_table::{DIVIDER, print_detail, print_table};
use std::collections::HashSet;

use super::format::{bool_str, fmt_ts, now_secs, opt_str, opt_ts, relative};
use super::lookup::fetch_present;
use super::period::fetch_all_periods;

#[derive(Subcommand, Debug)]
pub(super) enum LocationCmd {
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
            synced_members,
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
            (
                "synced_members",
                opt_str(&synced_members.map(|n| n.to_string())),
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

pub(super) async fn run(db: &impl Handler, cmd: LocationCmd) -> Result<()> {
    match cmd {
        LocationCmd::Get { ids } => {
            let locs =
                fetch_present(&ids, |ids| async move { Ok(db.get_locations(&ids).await?) }).await?;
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
    }
    Ok(())
}

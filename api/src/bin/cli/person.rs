//! `cli person`: members.

use anyhow::{Result, anyhow};
use clap::Subcommand;
use seslogin::audit::AuditingHandler;
use seslogin::db::{
    self, Handler, ListLocationsFilter, Location, LocationStore, Person, PersonStore,
    PersonUpdateShape, ScanCursor,
};
use seslogin::text_table::{DIVIDER, print_detail, print_table};
use seslogin::{badges, dynamodb};

use super::active_people::list_active_people;
use super::format::{decorate, opt_str, opt_ts};
use super::lookup::{fetch_present, location_names};

#[derive(Subcommand, Debug)]
pub(super) enum PersonCmd {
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

/// Write `email_key` on every person whose email is set. Opens its own handler with
/// `read_only = dry_run`, so a dry run only counts the rows it would stamp. Rows are
/// stamped whether or not they already carry a key: the scan does not return it, and
/// rewriting the same derived value is harmless.
pub(super) async fn run_person_stamp_email_keys(db_prefix: &str, dry_run: bool) -> Result<()> {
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

/// Clear the badge state of every member of the badge-enabled locations. See
/// [`PersonCmd::ClearBadges`]. Like `set-config-key`, opens its own handler, read-only
/// under `--dry-run`.
pub(super) async fn run_person_clear_badges(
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

pub(super) async fn run(db: &impl Handler, cmd: PersonCmd) -> Result<()> {
    match cmd {
        PersonCmd::Get { ids } => {
            let persons =
                fetch_present(&ids, |ids| async move { Ok(db.get_persons(&ids).await?) }).await?;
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
    }
    Ok(())
}

//! `cli nitc-group`, `cli nitc-tag` and `cli nitc-event`.

use anyhow::{Result, anyhow};
use chrono::NaiveDate;
use clap::Subcommand;
use seslogin::audit::AuditingHandler;
use seslogin::db::{CategoryStore, Handler, NitcEvent, NitcGroup, NitcGroupStore};
use seslogin::dynamodb;
use seslogin::text_table::{DIVIDER, print_detail, print_table};
use std::collections::HashMap;

use super::format::{decorate, opt_num, opt_ts};
use super::lookup::location_names;

#[derive(Subcommand, Debug)]
pub(super) enum NitcGroupCmd {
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
pub(super) enum NitcTagCmd {
    /// List NITC tags mirrored into our DB (the local copy `load-nitc-tags`
    /// populates from the SES API).
    List,
}

#[derive(Subcommand, Debug)]
pub(super) enum NitcEventCmd {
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

/// Create an NITC group. Opens its own DB handler in `read_only = dry_run` mode, so
/// a dry run cannot write even if a bug tried to; the write itself is also skipped
/// while dry-run.
pub(super) async fn run_nitc_group_create(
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
pub(super) async fn run_nitc_group_edit(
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
pub(super) async fn run_nitc_group_delete(db_prefix: &str, id: &str, dry_run: bool) -> Result<()> {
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

pub(super) async fn run_group(db: &impl Handler, cmd: NitcGroupCmd) -> Result<()> {
    match cmd {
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
        NitcGroupCmd::Create { .. } | NitcGroupCmd::Edit { .. } | NitcGroupCmd::Delete { .. } => {
            unreachable!(
                "nitc-group create/edit/delete is handled before the read-only DB is opened"
            )
        }
    }
    Ok(())
}

pub(super) async fn run_tag(db: &impl Handler, cmd: NitcTagCmd) -> Result<()> {
    match cmd {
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
    }
    Ok(())
}

pub(super) async fn run_event(db: &impl Handler, cmd: NitcEventCmd) -> Result<()> {
    match cmd {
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
    }
    Ok(())
}

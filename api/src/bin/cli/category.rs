//! `cli category`: activity categories.

use anyhow::{Result, anyhow};
use clap::Subcommand;
use seslogin::audit::AuditingHandler;
use seslogin::db::{Category, CategoryDisplay, CategoryStore, Handler, NitcGroupStore};
use seslogin::dynamodb;
use seslogin::text_table::{DIVIDER, print_detail, print_table};
use std::collections::HashMap;

use super::format::{bool_str, decorate, fmt_ts, opt_str};
use super::lookup::fetch_present;

#[derive(Subcommand, Debug)]
pub(super) enum CategoryCmd {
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

/// Create a category. Opens its own DB handler in `read_only = dry_run` mode, so a
/// dry run cannot write even if a bug tried to; the write itself is also skipped
/// while dry-run.
pub(super) async fn run_category_create(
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
pub(super) async fn run_category_edit(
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

pub(super) async fn run(db: &impl Handler, cmd: CategoryCmd) -> Result<()> {
    match cmd {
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
    }
    Ok(())
}

//! `cli user`: admin site users.

use anyhow::Result;
use clap::Subcommand;
use seslogin::db::{Handler, User};
use seslogin::text_table::{DIVIDER, print_detail, print_table};

use super::format::{bool_str, decorate, fmt_ts, opt_ts};
use super::lookup::{fetch_present, location_names};

#[derive(Subcommand, Debug)]
pub(super) enum UserCmd {
    /// Show one or more users by ID.
    Get { ids: Vec<String> },
    /// Look up a user by email.
    GetByEmail { email: String },
    /// List users.
    List,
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

pub(super) async fn run(db: &impl Handler, cmd: UserCmd) -> Result<()> {
    match cmd {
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
    }
    Ok(())
}

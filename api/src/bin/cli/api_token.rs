//! `cli api-token`: API tokens.

use anyhow::Result;
use clap::Subcommand;
use seslogin::db::{ApiToken, Handler, ListApiTokensFilter};
use seslogin::text_table::{DIVIDER, print_detail, print_table};

use super::format::{bool_str, decorate, fmt_ts, opt_ts, relative};
use super::lookup::{location_names, user_emails};

#[derive(Subcommand, Debug)]
pub(super) enum ApiTokenCmd {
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

pub(super) async fn run(db: &impl Handler, cmd: ApiTokenCmd) -> Result<()> {
    match cmd {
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
    }
    Ok(())
}

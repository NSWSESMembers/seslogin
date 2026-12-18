//! `cli ses`: reference data read live from the SES API.

use anyhow::{Result, anyhow};
use clap::Subcommand;
use seslogin::ses_api;
use seslogin::text_table::print_table;

#[derive(Subcommand, Debug)]
pub(super) enum SesCmd {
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

/// List live SES reference data (NITC types/tags, participant types). Self-contained:
/// no DB, just the SES API client built from env vars.
pub(super) async fn run_ses(cmd: &SesCmd) -> Result<()> {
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

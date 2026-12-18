//! `cli trophy`: perpetual trophies.

use anyhow::Result;
use clap::Subcommand;
use seslogin::db::Handler;
use seslogin::text_table::print_table;

use super::format::short_ts;

#[derive(Subcommand, Debug)]
pub(super) enum TrophyCmd {
    /// List who holds each of a unit's trophies, and each trophy's recent reigns.
    List {
        #[arg(long)]
        location: String,
        /// Finished reigns to show per trophy.
        #[arg(long, default_value_t = 5)]
        reigns: usize,
    },
}

pub(super) async fn run(db: &impl Handler, cmd: TrophyCmd) -> Result<()> {
    match cmd {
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
    }
    Ok(())
}

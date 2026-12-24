//! seslogin `cli` — a thin, ergonomic wrapper over the DB API.
//!
//! Each object type is a subcommand. `get <ids…>` shows one attribute per line
//! (with referenced IDs decoded to names in parens); `list` renders a table with
//! the ID in the first column. Commands that write do so straight away; pass the
//! global `--dry-run` to have them report what they would change instead.
//!
//! Each subcommand group has a module, with its arguments, its `run` (the read-only
//! commands) and the writes `run_cli` sends straight to it.
//!
//! Every `show_*` renderer in them destructures its record exhaustively — no `..` in any of the
//! patterns. That is deliberate: adding a field to one of the `db.rs` structs then
//! fails to compile here (E0027, "pattern does not mention field"), so a new field
//! can't quietly go missing from `get`. Fields we intentionally don't print are
//! bound as `field: _` with a reason, which keeps the trap armed for genuinely new
//! ones. Please keep it that way rather than reaching for `..`.

mod active_people;
mod activity_summary;
mod api_token;
mod category;
mod format;
mod kiosk_key;
mod location;
mod lookup;
mod metrics;
mod nitc;
mod period;
mod person;
mod scan;
mod ses;
mod session;
mod trophy;
mod user;

use activity_summary::ActivitySummaryCmd;
use anyhow::{Result, anyhow};
use api_token::ApiTokenCmd;
use category::{CategoryCmd, run_category_create, run_category_edit};
use clap::{Parser, Subcommand};
use kiosk_key::{KioskKeyCmd, run_kiosk_key_reconcile};
use location::LocationCmd;
use metrics::{MetricsCmd, run_metrics_backfill_activity};
use nitc::{
    NitcEventCmd, NitcGroupCmd, NitcTagCmd, run_nitc_group_create, run_nitc_group_delete,
    run_nitc_group_edit,
};
use period::{PeriodCmd, PeriodLinkCmd, run_period_create_signin, run_period_link};
use person::{PersonCmd, run_person_clear_badges, run_person_stamp_email_keys};
use scan::{ScanTableArg, run_scan};
use ses::{SesCmd, run_ses};
use seslogin::audit::{self, AuditContext};
use seslogin::db::Handler;
use seslogin::dynamodb;
use seslogin::request_metrics::{self, RequestMetrics};
use session::{SessionCmd, run_session_edit, run_session_retire_stale, run_session_set_config_key};
use std::sync::Arc;
use trophy::TrophyCmd;
use user::UserCmd;

#[derive(Parser, Debug)]
#[command(about = "Inspector and editor for the seslogin DB API")]
struct Cli {
    /// DynamoDB table prefix (e.g. "seslogin"). Falls back to the DB_PREFIX env var.
    #[arg(long, global = true)]
    db_prefix: Option<String>,

    /// Report what the command would change without writing anything. Only the
    /// write commands (`session set-config-key`, `session edit`, `person clear-badges`,
    /// `period-link issue`) act on it; the inspectors never write either way.
    #[arg(long, global = true, default_value_t = false)]
    dry_run: bool,

    #[command(subcommand)]
    object: Object,
}

#[derive(Subcommand, Debug)]
enum Object {
    /// Members synced from the SES API.
    Person {
        #[command(subcommand)]
        cmd: PersonCmd,
    },
    /// Locations (mapped to SES headquarters).
    Location {
        #[command(subcommand)]
        cmd: LocationCmd,
    },
    /// Kiosk/device sessions.
    Session {
        #[command(subcommand)]
        cmd: SessionCmd,
    },
    /// The `kiosk_key` table: which session each kiosk device key is bound to.
    KioskKey {
        #[command(subcommand)]
        cmd: KioskKeyCmd,
    },
    /// The `metric` table, behind the Prometheus metrics.
    Metrics {
        #[command(subcommand)]
        cmd: MetricsCmd,
    },
    /// Attendance periods.
    Period {
        #[command(subcommand)]
        cmd: PeriodCmd,
    },
    /// Activity categories.
    Category {
        #[command(subcommand)]
        cmd: CategoryCmd,
    },
    /// System admin users.
    User {
        #[command(subcommand)]
        cmd: UserCmd,
    },
    /// Programmatic API tokens.
    ApiToken {
        #[command(subcommand)]
        cmd: ApiTokenCmd,
    },
    /// NITC topic groups.
    NitcGroup {
        #[command(subcommand)]
        cmd: NitcGroupCmd,
    },
    /// NITC tags.
    NitcTag {
        #[command(subcommand)]
        cmd: NitcTagCmd,
    },
    /// NITC events.
    NitcEvent {
        #[command(subcommand)]
        cmd: NitcEventCmd,
    },
    /// A unit's perpetual trophies.
    Trophy {
        #[command(subcommand)]
        cmd: TrophyCmd,
    },
    /// Daily activity-summary email subscriptions.
    ActivitySummary {
        #[command(subcommand)]
        cmd: ActivitySummaryCmd,
    },
    /// Live reference data from the SES headquarters API: the NITC types and
    /// participant types NITC groups and categories point at by free-text value,
    /// plus the tags backing NITC groups. None of these is mirrored in our DB
    /// (unlike `nitc-tag list`, which reads the local mirror `load-nitc-tags`
    /// populates), so this talks to SES directly. Needs SES_API_BASE_URL /
    /// SES_API_KEY; touches no DB, so DB_PREFIX is not required.
    Ses {
        #[command(subcommand)]
        cmd: SesCmd,
    },
    /// Issue a secure single-period edit-link token. WRITES a hashed record to the
    /// `ephemeral_state` table.
    PeriodLink {
        #[command(subcommand)]
        cmd: PeriodLinkCmd,
    },
    /// Walk a whole table with a base-table scan, reporting rows that fail to hydrate.
    ///
    /// Unlike every other command here this bypasses the indexes, so it reaches rows no
    /// query can: a person with a malformed `location_id`, a soft-deleted period or
    /// session. Scans are expensive — `person` and `period` are the largest tables.
    Scan {
        #[arg(long)]
        table: ScanTableArg,
        /// Items examined per request. Not the number of rows returned.
        #[arg(long, default_value_t = 500)]
        limit: i32,
        /// Stop after this many pages instead of walking the whole table.
        #[arg(long)]
        max_pages: Option<usize>,
    },
    /// Generate new record IDs using the same scheme `db.rs` uses for every
    /// entity (12-char nanoid). Does not touch the DB or reserve/check
    /// anything — just a source of IDs to pass as `--id` to a `create`
    /// command, e.g. to pre-allocate an ID in one DB so it can be reused
    /// verbatim in another.
    Id {
        /// How many IDs to print, one per line.
        #[arg(long, default_value_t = 1)]
        count: usize,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    // Every write the CLI makes is audited as the `cli` system actor.
    audit::scope(AuditContext::system("cli"), run_cli()).await
}

async fn run_cli() -> Result<()> {
    tracing_subscriber::fmt::init();
    seslogin::load_cli_env();

    let cli = Cli::parse();

    // ID generation is self-contained and needs no DB — handle it before requiring DB_PREFIX.
    if let Object::Id { count } = &cli.object {
        for _ in 0..*count {
            println!("{}", dynamodb::new_id());
        }
        return Ok(());
    }

    // SES reference-data lookups talk to SES directly and touch no DB — handle
    // before requiring DB_PREFIX.
    if let Object::Ses { cmd } = &cli.object {
        return run_ses(cmd).await;
    }

    let db_prefix = cli
        .db_prefix
        .clone()
        .or_else(|| std::env::var("DB_PREFIX").ok())
        .ok_or_else(|| anyhow!("DB_PREFIX is required (flag or env var)"))?;

    // Issuing a period-link token is a write path, so it opens its own handler
    // (read-only under --dry-run) rather than the read-only one the inspectors share.
    if let Object::PeriodLink { cmd } = &cli.object {
        return run_period_link(&db_prefix, cmd, cli.dry_run).await;
    }

    // Same story for the session config bulk-write.
    if let Object::Session {
        cmd:
            SessionCmd::SetConfigKey {
                key,
                value,
                clear,
                location,
            },
    } = &cli.object
    {
        return run_session_set_config_key(
            &db_prefix,
            key,
            value.as_deref(),
            *clear,
            location.clone(),
            cli.dry_run,
        )
        .await;
    }

    if let Object::Person {
        cmd: PersonCmd::StampEmailKeys,
    } = &cli.object
    {
        return run_person_stamp_email_keys(&db_prefix, cli.dry_run).await;
    }

    // And for reconciling the kiosk_key shadow.
    if let Object::KioskKey {
        cmd: KioskKeyCmd::Reconcile,
    } = &cli.object
    {
        return run_kiosk_key_reconcile(&db_prefix, cli.dry_run).await;
    }

    // And for the metrics backfill.
    if let Object::Metrics {
        cmd: MetricsCmd::BackfillActivity,
    } = &cli.object
    {
        return run_metrics_backfill_activity(&db_prefix, cli.dry_run).await;
    }

    // And for retiring dead sessions.
    if let Object::Session {
        cmd: SessionCmd::RetireStale { grace_days },
    } = &cli.object
    {
        return run_session_retire_stale(&db_prefix, *grace_days, cli.dry_run).await;
    }
    if let Object::Session {
        cmd: SessionCmd::RemovePublicKeys,
    } = &cli.object
    {
        let db = dynamodb::Handler::new(&db_prefix, cli.dry_run).await;
        let (found, removed) = db.remove_session_public_keys().await?;
        if cli.dry_run {
            println!("[dry-run] {found} session row(s) still have a public_key");
        } else {
            println!(
                "removed public_key from {removed} of {found} session row(s); the rest changed meanwhile"
            );
        }
        return Ok(());
    }

    // And for wiping badge state.
    if let Object::Person {
        cmd: PersonCmd::ClearBadges { location },
    } = &cli.object
    {
        return run_person_clear_badges(&db_prefix, location.as_deref(), cli.dry_run).await;
    }

    // Category and NITC group writes: same story, each opens its own handler
    // (read-only under --dry-run) rather than the shared read-only one.
    if let Object::Category {
        cmd:
            CategoryCmd::Create {
                id,
                name,
                is_virtual,
                nitc_group,
                nitc_participant_type,
            },
    } = &cli.object
    {
        return run_category_create(
            &db_prefix,
            id.as_deref(),
            name,
            *is_virtual,
            nitc_group.as_deref(),
            nitc_participant_type.as_deref(),
            cli.dry_run,
        )
        .await;
    }

    if let Object::Category {
        cmd:
            CategoryCmd::Edit {
                id,
                name,
                enabled,
                is_virtual,
                nitc_group,
                clear_nitc_group,
                nitc_participant_type,
                clear_nitc_participant_type,
            },
    } = &cli.object
    {
        return run_category_edit(
            &db_prefix,
            id,
            name.clone(),
            *enabled,
            *is_virtual,
            nitc_group.clone(),
            *clear_nitc_group,
            nitc_participant_type.clone(),
            *clear_nitc_participant_type,
            cli.dry_run,
        )
        .await;
    }

    if let Object::NitcGroup {
        cmd:
            NitcGroupCmd::Create {
                id,
                nitc_type,
                tags,
            },
    } = &cli.object
    {
        return run_nitc_group_create(&db_prefix, id.as_deref(), nitc_type, tags, cli.dry_run)
            .await;
    }

    if let Object::NitcGroup {
        cmd:
            NitcGroupCmd::Edit {
                id,
                nitc_type,
                tags,
                clear_tags,
            },
    } = &cli.object
    {
        return run_nitc_group_edit(
            &db_prefix,
            id,
            nitc_type.as_deref(),
            tags,
            *clear_tags,
            cli.dry_run,
        )
        .await;
    }

    if let Object::NitcGroup {
        cmd: NitcGroupCmd::Delete { id },
    } = &cli.object
    {
        return run_nitc_group_delete(&db_prefix, id, cli.dry_run).await;
    }

    // Another write path: creating a backdated open sign-in. Opens its own
    // handler (read_only while dry-run) instead of the shared read-only one.
    if let Object::Period {
        cmd:
            PeriodCmd::CreateSignin {
                person,
                location,
                session,
                hours_ago,
                dry_run,
            },
    } = &cli.object
    {
        return run_period_create_signin(
            &db_prefix,
            person,
            location,
            session.as_deref(),
            *hours_ago,
            *dry_run,
        )
        .await;
    }

    // Another write path: forcing a session into the reactivation state. Opens
    // its own handler (read_only while dry-run) instead of the shared read-only one.
    if let Object::Session {
        cmd:
            SessionCmd::Edit {
                id,
                require_reactivation,
                dry_run,
            },
    } = &cli.object
    {
        return run_session_edit(&db_prefix, id, *require_reactivation, *dry_run).await;
    }

    let db = dynamodb::Handler::new(&db_prefix, true).await;

    let metrics = Arc::new(RequestMetrics::default());
    request_metrics::METRICS
        .scope(metrics.clone(), async move { run(&db, cli.object).await })
        .await?;

    tracing::info!(
        "total rru={:.1} wru={:.1}",
        metrics.read_units(),
        metrics.write_units(),
    );

    Ok(())
}

async fn run(db: &impl Handler, object: Object) -> Result<()> {
    match object {
        Object::Person { cmd } => person::run(db, cmd).await?,
        Object::Location { cmd } => location::run(db, cmd).await?,
        Object::Session { cmd } => session::run(db, cmd).await?,
        Object::Period { cmd } => period::run(db, cmd).await?,
        Object::Category { cmd } => category::run(db, cmd).await?,
        Object::User { cmd } => user::run(db, cmd).await?,
        Object::ApiToken { cmd } => api_token::run(db, cmd).await?,
        Object::NitcGroup { cmd } => nitc::run_group(db, cmd).await?,
        Object::NitcTag { cmd } => nitc::run_tag(db, cmd).await?,
        Object::Trophy { cmd } => trophy::run(db, cmd).await?,
        Object::NitcEvent { cmd } => nitc::run_event(db, cmd).await?,
        Object::ActivitySummary { cmd } => activity_summary::run(db, cmd).await?,
        Object::Scan {
            table,
            limit,
            max_pages,
        } => {
            run_scan(db, table, limit, max_pages).await?;
        }
        // Handled in `main` before the shared read-only DB is opened.
        Object::KioskKey { .. } => {
            unreachable!("kiosk-key reconcile is handled before the read-only DB is opened")
        }
        Object::Metrics { .. } => {
            unreachable!("metrics backfill is handled before the read-only DB is opened")
        }
        Object::Id { .. } => unreachable!("id is handled before DB setup"),
        Object::Ses { .. } => unreachable!("ses is handled before DB setup"),
        // Handled in `main` before the shared read-only DB is opened.
        Object::PeriodLink { .. } => {
            unreachable!("period-link is handled before the read-only DB is opened")
        }
    }
    Ok(())
}

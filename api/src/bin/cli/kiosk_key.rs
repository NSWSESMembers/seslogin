//! `cli kiosk-key`: the `kiosk_key` table.

use anyhow::{Result, anyhow};
use clap::Subcommand;
use seslogin::audit::AuditingHandler;
use seslogin::dynamodb;
use seslogin::text_table::print_table;

use super::format::now_secs;

#[derive(Subcommand, Debug)]
pub(super) enum KioskKeyCmd {
    /// Make `kiosk_key` agree with the session rows, which still decide which session
    /// holds which key (plans/kiosk-key-binding.md): bind missing, unbound and wrong
    /// rows to the session holding their key, and unbind rows naming a session that
    /// doesn't. A key more than one live session holds is reported and left alone, and
    /// exits non-zero. WRITES to the `kiosk_key` table — pass the global `--dry-run` to
    /// preview instead.
    Reconcile,
}

/// Bulk-set or clear one JSON config key across active sessions. Opens its own DB
/// handler since this writes to the `session` table when not in dry-run mode;
/// `read_only` on the handler is set to `dry_run` itself, so a dry run cannot write
/// even if a bug elsewhere tried to.
///
/// `value_json` and `clear` are mutually exclusive and clap enforces that exactly
/// one is given, so `value_json.is_some() == !clear` always holds here.
pub(super) async fn run_kiosk_key_reconcile(db_prefix: &str, dry_run: bool) -> Result<()> {
    let db = AuditingHandler::new(dynamodb::Handler::new(db_prefix, dry_run).await);
    let summary = seslogin::kiosk_key_reconcile::run(&db, now_secs(), dry_run).await?;
    let plan = &summary.plan;

    let mut rows: Vec<Vec<String>> = plan
        .bind
        .iter()
        .map(|b| {
            vec![
                b.fingerprint.clone(),
                "bind".to_string(),
                b.session_id.clone(),
                b.reason.describe(),
            ]
        })
        .collect();
    rows.extend(plan.unbind.iter().map(|k| {
        vec![
            k.fingerprint.clone(),
            "unbind".to_string(),
            k.session_id.clone().unwrap_or_default(),
            "session doesn't hold it".to_string(),
        ]
    }));
    rows.extend(plan.duplicates.iter().map(|(fingerprint, ids)| {
        vec![
            fingerprint.clone(),
            "LEFT ALONE".to_string(),
            ids.join(", "),
            "held by more than one live session".to_string(),
        ]
    }));
    rows.extend(plan.keyless.iter().map(|id| {
        vec![
            String::new(),
            "LEFT ALONE".to_string(),
            id.clone(),
            "no kiosk_key row with its public key: set the kiosk up again".to_string(),
        ]
    }));
    print_table(&["fingerprint", "action", "session", "why"], &rows);

    let changes = plan.bind.len() + plan.unbind.len();
    println!(
        "\n{} session(s) and {} kiosk_key row(s) scanned; {}{}{}{}",
        summary.sessions_scanned,
        summary.keys_scanned,
        if dry_run {
            format!("{changes} would be repaired")
        } else {
            format!("{} repaired", summary.repaired)
        },
        if summary.skipped_changed > 0 {
            format!(
                "; {} left alone (changed since the scan)",
                summary.skipped_changed
            )
        } else {
            String::new()
        },
        if summary.failed > 0 {
            format!("; {} failed", summary.failed)
        } else {
            String::new()
        },
        if summary.unreadable > 0 {
            format!("; {} unreadable row(s)", summary.unreadable)
        } else {
            String::new()
        },
    );
    if summary.needs_attention() {
        return Err(anyhow!(
            "kiosk_key reconcile needs attention: see the rows marked LEFT ALONE and the log"
        ));
    }
    Ok(())
}

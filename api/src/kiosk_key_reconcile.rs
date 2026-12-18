//! Make the `kiosk_key` table agree with the session rows (SCHEMA.md's `kiosk_key`).
//!
//! Both tables say which session holds which key, and every write keeps them together.
//! A write can still be missed: one made before the mirroring code was deployed, by an
//! environment still running older code (prod, preprod and qa share a database), or by
//! a best-effort write that failed. This finds and repairs every disagreement.
//!
//! The session side is the truth here. Each repair is a transaction conditional on the
//! session row still saying what the plan read, so a kiosk being set up in the meantime
//! is left alone and the next run sees it. A key held by more than one live session is
//! the very failure the plan exists to prevent, and neither row says which is right, so
//! it is reported and never touched.

use std::collections::{BTreeMap, HashMap};

use tracing::{error, info, warn};

use crate::db::{self, Handler, KioskKey, KioskKeyStore, Session};

/// Rows examined per session scan request.
const SCAN_PAGE_LIMIT: i32 = 500;

/// Why a key row needs binding to its session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BindReason {
    /// The row exists but is bound to nothing.
    Unbound,
    /// The row names another session.
    OtherSession(String),
}

impl BindReason {
    pub fn describe(&self) -> String {
        match self {
            Self::Unbound => "row unbound".to_string(),
            Self::OtherSession(id) => format!("row names {id}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bind {
    pub fingerprint: String,
    pub public_key: String,
    pub session_id: String,
    pub reason: BindReason,
}

/// What a run would change.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// Key rows to bind to the session that holds them.
    pub bind: Vec<Bind>,
    /// Key rows naming a session that doesn't hold their key.
    pub unbind: Vec<KioskKey>,
    /// Keys more than one live session holds, with those sessions' ids. Not repaired.
    pub duplicates: Vec<(String, Vec<String>)>,
    /// Sessions holding a key with no `kiosk_key` row, or a row with no public key, so
    /// there is nothing to rebuild the binding from: the kiosk has to be set up again.
    /// Not repaired.
    pub keyless: Vec<String>,
}

impl Plan {
    pub fn is_clean(&self) -> bool {
        self.bind.is_empty()
            && self.unbind.is_empty()
            && self.duplicates.is_empty()
            && self.keyless.is_empty()
    }
}

/// Compare the session rows with the key rows. `sessions` may include deleted rows.
pub fn plan(sessions: &[Session], keys: &[KioskKey]) -> Plan {
    let mut holders: BTreeMap<&str, Vec<&Session>> = BTreeMap::new();
    for session in sessions.iter().filter(|s| s.active) {
        if let Some(fingerprint) = session.key_fingerprint.as_deref() {
            holders.entry(fingerprint).or_default().push(session);
        }
    }
    let rows: HashMap<&str, &KioskKey> = keys.iter().map(|k| (k.fingerprint.as_str(), k)).collect();

    let mut plan = Plan::default();
    for (&fingerprint, sessions) in &holders {
        let [session] = sessions.as_slice() else {
            let mut ids: Vec<String> = sessions.iter().map(|s| s.id.clone()).collect();
            ids.sort();
            plan.duplicates.push((fingerprint.to_string(), ids));
            continue;
        };
        // The public key to bind with is the key row's: sessions don't keep one. A key
        // with no row, or a row with no public key, has nothing to rebuild it from.
        let Some(row) = rows.get(fingerprint).copied() else {
            plan.keyless.push(session.id.clone());
            continue;
        };
        let reason = match row.session_id.as_deref() {
            Some(id) if id == session.id => continue,
            Some(id) => BindReason::OtherSession(id.to_string()),
            None => BindReason::Unbound,
        };
        let Some(public_key) = row.public_key.clone() else {
            plan.keyless.push(session.id.clone());
            continue;
        };
        plan.bind.push(Bind {
            fingerprint: fingerprint.to_string(),
            public_key,
            session_id: session.id.clone(),
            reason,
        });
    }
    let mut unbind: Vec<KioskKey> = keys
        .iter()
        .filter(|k| k.session_id.is_some() && !holders.contains_key(k.fingerprint.as_str()))
        .cloned()
        .collect();
    unbind.sort_by(|a, b| a.fingerprint.cmp(&b.fingerprint));
    plan.unbind = unbind;
    plan
}

/// What a run did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub sessions_scanned: usize,
    pub keys_scanned: usize,
    /// Rows of either table that couldn't be read. They are left out of the plan.
    pub unreadable: usize,
    pub plan: Plan,
    /// Repairs made. Always 0 on a dry run.
    pub repaired: usize,
    /// Repairs skipped because the rows changed since they were read.
    pub skipped_changed: usize,
    pub failed: usize,
}

impl Summary {
    /// Whether a human needs to look: unreadable rows, failed repairs, or keys the run
    /// can't repair.
    pub fn needs_attention(&self) -> bool {
        self.unreadable > 0
            || self.failed > 0
            || !self.plan.duplicates.is_empty()
            || !self.plan.keyless.is_empty()
    }
}

/// Most lines of each kind [`Summary::report`] lists before summarising the rest.
const REPORT_LINES_PER_KIND: usize = 20;

impl Summary {
    /// A plain-text account of what disagrees, for an alert. `None` when nothing does
    /// and nothing needs a human: the tables agree.
    pub fn report(&self) -> Option<String> {
        if self.plan.is_clean() && !self.needs_attention() {
            return None;
        }
        let mut out = format!(
            "kiosk_key disagrees with the session rows ({} session(s) and {} key row(s) \
             scanned).\n",
            self.sessions_scanned, self.keys_scanned
        );
        let mut section = |title: &str, lines: Vec<String>| {
            if lines.is_empty() {
                return;
            }
            out.push_str(&format!("\n{title} ({}):\n", lines.len()));
            for line in lines.iter().take(REPORT_LINES_PER_KIND) {
                out.push_str(&format!("  - {line}\n"));
            }
            if lines.len() > REPORT_LINES_PER_KIND {
                out.push_str(&format!(
                    "  … and {} more\n",
                    lines.len() - REPORT_LINES_PER_KIND
                ));
            }
        };
        section(
            "Key rows to bind to the session holding the key",
            self.plan
                .bind
                .iter()
                .map(|b| {
                    format!(
                        "{} → {} ({})",
                        b.fingerprint,
                        b.session_id,
                        b.reason.describe()
                    )
                })
                .collect(),
        );
        section(
            "Key rows naming a session that doesn't hold the key",
            self.plan
                .unbind
                .iter()
                .map(|k| {
                    format!(
                        "{} → {}",
                        k.fingerprint,
                        k.session_id.as_deref().unwrap_or("?")
                    )
                })
                .collect(),
        );
        section(
            "Keys held by more than one live session (not repairable)",
            self.plan
                .duplicates
                .iter()
                .map(|(fp, ids)| format!("{fp}: {}", ids.join(", ")))
                .collect(),
        );
        section(
            "Sessions whose key has no kiosk_key row with its public key (not repairable: set the kiosk up again)",
            self.plan.keyless.clone(),
        );
        if self.unreadable > 0 {
            out.push_str(&format!("\n{} row(s) couldn't be read.\n", self.unreadable));
        }
        if self.failed > 0 {
            out.push_str(&format!("\n{} repair(s) failed.\n", self.failed));
        }
        Some(out)
    }
}

/// Read both tables, plan, and (unless `dry_run`) repair. Fails only if a scan does.
pub async fn run<D: Handler + KioskKeyStore>(
    db: &D,
    now: u64,
    dry_run: bool,
) -> db::Result<Summary> {
    let mut summary = Summary::default();
    let mut sessions = Vec::new();
    let mut cursor = None;
    loop {
        let page = db.scan_sessions(cursor, SCAN_PAGE_LIMIT).await?;
        for row in page.rows {
            summary.sessions_scanned += 1;
            match row {
                Ok(session) => sessions.push(session),
                Err(e) => {
                    error!("Skipping unreadable session row: {e}");
                    summary.unreadable += 1;
                }
            }
        }
        cursor = page.next;
        if cursor.is_none() {
            break;
        }
    }
    let mut keys = Vec::new();
    for row in db.list_kiosk_keys().await? {
        summary.keys_scanned += 1;
        match row {
            Ok(key) => keys.push(key),
            Err(e) => {
                error!("Skipping unreadable kiosk_key row: {e}");
                summary.unreadable += 1;
            }
        }
    }

    summary.plan = plan(&sessions, &keys);
    for (fingerprint, ids) in &summary.plan.duplicates {
        error!("Kiosk key {fingerprint} is held by more than one live session: {ids:?}");
    }
    for id in &summary.plan.keyless {
        error!(
            "Kiosk session {id} holds a key with no public key on record (no usable kiosk_key row)"
        );
    }
    if dry_run {
        return Ok(summary);
    }

    for bind in &summary.plan.bind {
        match db
            .repair_kiosk_key_binding(&bind.fingerprint, &bind.public_key, &bind.session_id)
            .await
        {
            Ok(true) => {
                info!(
                    "Bound kiosk key {} to session {} ({})",
                    bind.fingerprint,
                    bind.session_id,
                    bind.reason.describe()
                );
                summary.repaired += 1;
            }
            Ok(false) => summary.skipped_changed += 1,
            Err(e) => {
                warn!("Failed to bind kiosk key {}: {e}", bind.fingerprint);
                summary.failed += 1;
            }
        }
    }
    for row in &summary.plan.unbind {
        match db.repair_kiosk_key_unbind(row, now).await {
            Ok(true) => {
                info!(
                    "Unbound kiosk key {} from session {:?}, which doesn't hold it",
                    row.fingerprint, row.session_id
                );
                summary.repaired += 1;
            }
            Ok(false) => summary.skipped_changed += 1,
            Err(e) => {
                warn!("Failed to unbind kiosk key {}: {e}", row.fingerprint);
                summary.failed += 1;
            }
        }
    }
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: &str, fingerprint: Option<&str>, active: bool) -> Session {
        Session {
            id: id.to_string(),
            name: id.to_string(),
            location_id: "loc".to_string(),
            active,
            last_contact: None,
            client_version: None,
            client_info: None,
            client_info_updated_at: None,
            config: serde_json::Map::new(),
            healthcheck_url: None,
            key_fingerprint: fingerprint.map(str::to_string),
            key_expires_at: None,
            key_released_at: None,
            retired_at: None,
            version: 1,
            offline_alert: Default::default(),
            created_at: None,
            updated_at: None,
        }
    }

    fn key(fingerprint: &str, session_id: Option<&str>) -> KioskKey {
        KioskKey {
            fingerprint: fingerprint.to_string(),
            public_key: Some(format!("pk-{fingerprint}")),
            session_id: session_id.map(str::to_string),
            ..KioskKey::default()
        }
    }

    #[test]
    fn agreeing_tables_plan_nothing() {
        let plan = plan(
            &[
                session("s1", Some("f1"), true),
                session("gone", None, false),
            ],
            &[key("f1", Some("s1")), key("asking", None)],
        );
        assert!(plan.is_clean(), "{plan:?}");
    }

    #[test]
    fn each_disagreement_is_planned() {
        let plan = plan(
            &[
                session("s2", Some("f2"), true),
                session("s3", Some("f3"), true),
                session("deleted", Some("f5"), false),
            ],
            &[
                key("f2", None),
                key("f3", Some("other")),
                key("f5", Some("deleted")),
                key("f6", Some("missing-session")),
            ],
        );
        let binds: Vec<(&str, &str, BindReason)> = plan
            .bind
            .iter()
            .map(|b| {
                (
                    b.fingerprint.as_str(),
                    b.public_key.as_str(),
                    b.reason.clone(),
                )
            })
            .collect();
        assert_eq!(
            binds,
            vec![
                ("f2", "pk-f2", BindReason::Unbound),
                ("f3", "pk-f3", BindReason::OtherSession("other".to_string())),
            ]
        );
        let unbind: Vec<&str> = plan.unbind.iter().map(|k| k.fingerprint.as_str()).collect();
        assert_eq!(unbind, vec!["f5", "f6"]);
        assert!(plan.duplicates.is_empty());
        assert!(plan.keyless.is_empty());
    }

    /// The public key is only on the key row, so a session whose key has no row, or a
    /// row with no public key, has nothing to rebuild the binding from.
    #[test]
    fn a_key_with_no_usable_row_is_reported() {
        let mut no_pk = key("f2", None);
        no_pk.public_key = None;
        let plan = plan(
            &[
                session("s1", Some("f1"), true),
                session("s2", Some("f2"), true),
            ],
            &[no_pk],
        );
        assert!(plan.bind.is_empty(), "{plan:?}");
        assert_eq!(plan.keyless, vec!["s1".to_string(), "s2".to_string()]);
    }

    #[test]
    fn agreeing_tables_report_nothing() {
        let summary = Summary {
            sessions_scanned: 1,
            keys_scanned: 1,
            plan: plan(&[session("s1", Some("f1"), true)], &[key("f1", Some("s1"))]),
            ..Summary::default()
        };
        assert_eq!(summary.report(), None);
    }

    #[test]
    fn the_report_lists_each_kind_of_disagreement() {
        let summary = Summary {
            sessions_scanned: 3,
            keys_scanned: 1,
            plan: plan(
                &[
                    session("s1", Some("f1"), true),
                    session("s2", Some("f2"), true),
                    session("s3", Some("f2"), true),
                    session("s4", Some("f4"), true),
                ],
                &[key("f9", Some("gone")), key("f1", None)],
            ),
            unreadable: 1,
            ..Summary::default()
        };
        let report = summary.report().expect("a report");
        assert!(report.contains("f1 → s1 (row unbound)"), "{report}");
        assert!(
            report.contains("not repairable: set the kiosk up again"),
            "{report}"
        );
        assert!(report.contains("s4"), "{report}");
        assert!(report.contains("f9 → gone"), "{report}");
        assert!(report.contains("f2: s2, s3"), "{report}");
        assert!(report.contains("1 row(s) couldn't be read"), "{report}");
    }

    #[test]
    fn a_long_report_is_cut_short() {
        let sessions: Vec<Session> = (0..25)
            .map(|i| session(&format!("s{i:02}"), Some(&format!("f{i:02}")), true))
            .collect();
        let summary = Summary {
            plan: plan(&sessions, &[]),
            ..Summary::default()
        };
        let report = summary.report().unwrap();
        assert!(report.contains("(25):"), "{report}");
        assert!(report.contains("… and 5 more"), "{report}");
        assert!(!report.contains("s24"), "{report}");
    }

    /// Neither session row says which is right, so the key's row is left alone too.
    #[test]
    fn a_key_two_live_sessions_hold_is_reported_not_repaired() {
        let plan = plan(
            &[
                session("s1", Some("f1"), true),
                session("s2", Some("f1"), true),
            ],
            &[key("f1", Some("s3"))],
        );
        assert_eq!(
            plan.duplicates,
            vec![("f1".to_string(), vec!["s1".to_string(), "s2".to_string()])]
        );
        assert!(plan.bind.is_empty());
        assert!(plan.unbind.is_empty());
    }
}

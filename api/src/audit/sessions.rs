//! Auditing for kiosk sessions: what a write's diff shows, and [`db::SessionStore`] for
//! [`AuditingHandler`].

use crate::db::{self, AuditAction, AuditEntityType, AuditFieldChange, ListSessionsQuery, Session};

use super::{
    AuditingHandler, Fields, Recorded, creation, diff, flag, map, num, opt_num, opt_text, redacted,
    string_set, text,
};

/// `public_key` says whether the session holds a key, shown only as `"[redacted]"`. The
/// key itself is on its `kiosk_key` row now, so presence comes from `key_fingerprint`,
/// under the field name earlier entries use.
/// `active` is carried so a soft delete reads `true → false`; it is dropped from a
/// creation, where it would only say the obvious.
pub(super) fn session_fields(s: &Session) -> Fields {
    Fields::default()
        .with("name", text(&s.name))
        .with("location_id", text(&s.location_id))
        .with("config", map(&s.config))
        .with("healthcheck_url", opt_text(s.healthcheck_url.as_deref()))
        .with("active", flag(s.active))
        .with("public_key", s.key_fingerprint.as_ref().and(redacted()))
        .with("key_expires_at", opt_num(s.key_expires_at))
        .with("key_released_at", opt_num(s.key_released_at))
        .with("retired_at", opt_num(s.retired_at))
        .with(
            "offline_alert_enabled",
            offline_flag(s.offline_alert.enabled),
        )
        .with(
            "offline_alert_after_secs",
            opt_num(s.offline_alert.after_secs),
        )
        .with(
            "offline_alert_user_ids",
            string_set(&s.offline_alert.user_ids),
        )
}

/// Absent when off, as the attribute is, so a kiosk that never had alerts set doesn't
/// diff against one turned off again.
fn offline_flag(enabled: bool) -> Option<serde_json::Value> {
    enabled.then_some(serde_json::Value::Bool(true))
}

pub(super) fn session_create_changes(s: &Session) -> Vec<AuditFieldChange> {
    creation(&session_fields(s))
        .into_iter()
        .filter(|c| c.field != "active")
        .collect()
}

/// Whether `update_session` with this shape is audited. `Info` is the kiosk's own
/// `last_contact`/client-info heartbeat, and `OfflineAlerted`/`OfflineAlertCleared` the
/// offline alert worker's record of what it sent: plumbing, deliberately not audited.
pub(super) fn session_shape_is_audited(shape: &db::SessionUpdateShape<'_>) -> bool {
    !matches!(
        shape,
        db::SessionUpdateShape::Info { .. }
            | db::SessionUpdateShape::OfflineAlerted { .. }
            | db::SessionUpdateShape::OfflineAlertCleared { .. }
    )
}

pub(super) fn session_update_changes(
    before: Option<&Session>,
    shape: &db::SessionUpdateShape<'_>,
    now: u64,
) -> (AuditAction, Vec<AuditFieldChange>) {
    let before = before.map(session_fields).unwrap_or_default();
    let mut after = before.clone();
    let mut action = AuditAction::Update;
    match shape {
        db::SessionUpdateShape::Fields {
            name,
            config,
            healthcheck_url,
        } => {
            after.set("name", text(name));
            after.set("config", map(config));
            after.set("healthcheck_url", opt_text(*healthcheck_url));
        }
        db::SessionUpdateShape::Info { .. }
        | db::SessionUpdateShape::OfflineAlerted { .. }
        | db::SessionUpdateShape::OfflineAlertCleared { .. } => {}
        db::SessionUpdateShape::ExtendKey { expires_at, .. } => {
            after.set("key_expires_at", num(*expires_at));
        }
        db::SessionUpdateShape::ReleaseKey { .. } => {
            after.set("public_key", None);
            after.set("key_expires_at", None);
            after.set("key_released_at", num(now));
        }
        db::SessionUpdateShape::Delete => {
            action = AuditAction::Delete;
            after.set("active", flag(false));
            after.set("public_key", None);
            after.set("key_expires_at", None);
        }
        db::SessionUpdateShape::OfflineAlert {
            enabled,
            after_secs,
            user_ids,
        } => {
            after.set("offline_alert_enabled", offline_flag(*enabled));
            after.set("offline_alert_after_secs", opt_num(*after_secs));
            after.set("offline_alert_user_ids", string_set(user_ids));
        }
        db::SessionUpdateShape::Retire { .. } => {
            action = AuditAction::Delete;
            after.set("active", flag(false));
            after.set("public_key", None);
            after.set("key_expires_at", None);
            after.set("retired_at", num(now));
        }
    }
    (action, diff(&before, &after))
}

/// An existing session moved onto another device's key by
/// [`db::SessionStore::bind_session_key`].
pub(super) fn session_rekey_changes(
    before: &Session,
    expires_at: u64,
    now: u64,
) -> Vec<AuditFieldChange> {
    let before = session_fields(before);
    let mut after = before.clone();
    // The keys are redacted alike, so mark the move: else it reads like a reactivation.
    after.set("key_replaced_at", num(now));
    after.set("public_key", redacted());
    after.set("key_expires_at", num(expires_at));
    after.set("key_released_at", None);
    diff(&before, &after)
}

pub(super) fn session_label_after(
    before: Option<&Session>,
    shape: &db::SessionUpdateShape<'_>,
) -> Option<String> {
    match shape {
        db::SessionUpdateShape::Fields { name, .. } => Some(name.to_string()),
        _ => before.map(|s| s.name.clone()),
    }
}

impl<D: db::Handler> db::SessionStore for AuditingHandler<D> {
    async fn create_session(
        &self,
        location_id: &str,
        name: &str,
        config: &serde_json::Map<String, serde_json::Value>,
        healthcheck_url: Option<&str>,
        key: db::SessionKeyParams<'_>,
    ) -> db::Result<Session> {
        let session = self
            .inner
            .create_session(location_id, name, config, healthcheck_url, key)
            .await?;
        self.record_create(
            AuditEntityType::Session,
            &session.id,
            Some(session.name.clone()),
            vec![session.location_id.clone()],
            session_create_changes(&session),
        )
        .await;
        Ok(session)
    }
    async fn update_session(
        &self,
        id: &str,
        change: db::SessionUpdateShape<'_>,
    ) -> db::Result<Option<u64>> {
        if !session_shape_is_audited(&change) {
            return self.inner.update_session(id, change).await;
        }
        let before = self.before_session(id).await;
        let (action, changes) =
            session_update_changes(before.as_ref(), &change, crate::clock::now_sec());
        let label = session_label_after(before.as_ref(), &change);
        let location_ids: Vec<String> = before.iter().map(|s| s.location_id.clone()).collect();
        let version = self.inner.update_session(id, change).await?;
        self.record(Recorded {
            entity_type: AuditEntityType::Session,
            entity_id: id,
            action,
            label,
            location_ids,
            changes,
        })
        .await;
        Ok(version)
    }
    async fn bind_session_key(
        &self,
        bind: db::SessionKeyBind<'_>,
    ) -> db::Result<Result<db::SessionKeyBound, db::SessionKeyBindConflict>> {
        // The befores are the rows the write was conditional on, so no read is needed.
        let bound = match self.inner.bind_session_key(bind).await? {
            Ok(bound) => bound,
            Err(conflict) => return Ok(Err(conflict)),
        };
        let release = db::SessionUpdateShape::ReleaseKey {
            fingerprint: bind.key.fingerprint,
        };
        if let Some(holder) = bind.release {
            let (action, changes) = session_update_changes(Some(holder), &release, bind.now);
            self.record(Recorded {
                entity_type: AuditEntityType::Session,
                entity_id: &holder.id,
                action,
                label: Some(holder.name.clone()),
                location_ids: vec![holder.location_id.clone()],
                changes,
            })
            .await;
        }
        match bind.target {
            db::SessionKeyTarget::New { .. } => {
                self.record_create(
                    AuditEntityType::Session,
                    &bound.session.id,
                    Some(bound.session.name.clone()),
                    vec![bound.session.location_id.clone()],
                    session_create_changes(&bound.session),
                )
                .await;
            }
            db::SessionKeyTarget::Existing(existing) => {
                // Bound to the key it already held: a reactivation, recorded as the key
                // extension it is rather than as a move to another computer.
                let changes = if existing.key_fingerprint.as_deref() == Some(bind.key.fingerprint) {
                    session_update_changes(
                        Some(existing),
                        &db::SessionUpdateShape::ExtendKey {
                            expires_at: bind.key.expires_at,
                            fingerprint: bind.key.fingerprint,
                        },
                        bind.now,
                    )
                    .1
                } else {
                    session_rekey_changes(existing, bind.key.expires_at, bind.now)
                };
                self.record(Recorded {
                    entity_type: AuditEntityType::Session,
                    entity_id: &existing.id,
                    action: AuditAction::Update,
                    label: Some(existing.name.clone()),
                    location_ids: vec![existing.location_id.clone()],
                    changes,
                })
                .await;
            }
        }
        Ok(Ok(bound))
    }
    async fn get_sessions<T: AsRef<str> + Sync>(
        &self,
        ids: &[T],
    ) -> db::Result<Vec<Option<Session>>> {
        self.inner.get_sessions(ids).await
    }
    async fn get_session_consistent(&self, id: &str) -> db::Result<Option<Session>> {
        self.inner.get_session_consistent(id).await
    }
    async fn list_sessions(&self, query: ListSessionsQuery) -> db::Result<Vec<Session>> {
        self.inner.list_sessions(query).await
    }
    async fn scan_sessions(
        &self,
        cursor: Option<db::ScanCursor>,
        limit: i32,
    ) -> db::Result<db::ScanPage<Session>> {
        self.inner.scan_sessions(cursor, limit).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::REDACTED;
    use crate::audit::test_support::*;
    use serde_json::json;

    #[test]
    fn session_create_redacts_the_key() {
        let mut keyed = session();
        keyed.key_fingerprint = Some("deadbeef".into());
        keyed.key_expires_at = Some(5000);

        let keyed_changes = session_create_changes(&keyed);
        assert!(!fields(&keyed_changes).contains(&"active"));
        assert_eq!(
            change(&keyed_changes, "public_key").after,
            Some(json!(REDACTED))
        );
        let keyed_json = serde_json::to_string(&keyed_changes).unwrap();
        assert!(!keyed_json.contains("deadbeef"), "{keyed_json}");
    }

    #[test]
    fn session_offline_alert_changes() {
        let (action, changes) = session_update_changes(
            Some(&session()),
            &db::SessionUpdateShape::OfflineAlert {
                enabled: true,
                after_secs: Some(1800),
                user_ids: &["u2".to_string(), "u1".to_string()],
            },
            1,
        );
        assert_eq!(action, AuditAction::Update);
        assert_eq!(
            fields(&changes),
            vec![
                "offline_alert_enabled",
                "offline_alert_after_secs",
                "offline_alert_user_ids"
            ]
        );
        assert_eq!(
            change(&changes, "offline_alert_user_ids").after,
            Some(json!(["u1", "u2"]))
        );

        // Turned off again, keeping the people: only the switch changes.
        let mut on = session();
        on.offline_alert = db::OfflineAlert {
            enabled: true,
            after_secs: Some(1800),
            user_ids: vec!["u1".to_string()],
            alerted_last_contact: Some(5),
        };
        let (_, changes) = session_update_changes(
            Some(&on),
            &db::SessionUpdateShape::OfflineAlert {
                enabled: false,
                after_secs: Some(1800),
                user_ids: &["u1".to_string()],
            },
            1,
        );
        assert_eq!(fields(&changes), vec!["offline_alert_enabled"]);
        assert_eq!(change(&changes, "offline_alert_enabled").after, None);
    }

    #[test]
    fn session_update_shapes() {
        let mut keyed = session();
        keyed.key_fingerprint = Some("fp".into());
        keyed.key_expires_at = Some(5000);

        let (action, changes) = session_update_changes(
            Some(&keyed),
            &db::SessionUpdateShape::ExtendKey {
                expires_at: 9000,
                fingerprint: "fp",
            },
            1,
        );
        assert_eq!(action, AuditAction::Update);
        assert_eq!(fields(&changes), vec!["key_expires_at"]);

        let (action, changes) = session_update_changes(
            Some(&keyed),
            &db::SessionUpdateShape::ReleaseKey { fingerprint: "fp" },
            77,
        );
        assert_eq!(action, AuditAction::Update);
        assert_eq!(
            fields(&changes),
            vec!["public_key", "key_expires_at", "key_released_at"]
        );
        assert_eq!(change(&changes, "public_key").before, Some(json!(REDACTED)));
        assert_eq!(change(&changes, "key_released_at").after, Some(json!(77)));

        // A released leftover given a new device's key: key back, released stamp gone.
        let mut released = session();
        released.key_released_at = Some(77);
        let changes = session_rekey_changes(&released, 9000, 1);
        assert_eq!(
            fields(&changes),
            vec![
                "public_key",
                "key_expires_at",
                "key_released_at",
                "key_replaced_at"
            ]
        );
        assert_eq!(change(&changes, "public_key").after, Some(json!(REDACTED)));

        // A working kiosk moved to another computer: marked, not just a new expiry like a reactivation.
        let changes = session_rekey_changes(&keyed, 9000, 77);
        assert_eq!(fields(&changes), vec!["key_expires_at", "key_replaced_at"]);
        assert_eq!(change(&changes, "key_replaced_at").after, Some(json!(77)));

        let (action, changes) =
            session_update_changes(Some(&keyed), &db::SessionUpdateShape::Delete, 1);
        assert_eq!(action, AuditAction::Delete);
        assert_eq!(change(&changes, "active").before, Some(json!(true)));
        assert_eq!(change(&changes, "active").after, Some(json!(false)));

        // Retiring an expired key session reads as a delete that also stamps
        // `retired_at`, so the log tells it apart from an admin's delete.
        let (action, changes) = session_update_changes(
            Some(&keyed),
            &db::SessionUpdateShape::Retire {
                reason: db::RetireReason::KeyExpired,
                unusable_before: 100,
            },
            900,
        );
        assert_eq!(action, AuditAction::Delete);
        assert_eq!(
            fields(&changes),
            vec!["active", "public_key", "key_expires_at", "retired_at"]
        );
        assert_eq!(change(&changes, "public_key").before, Some(json!(REDACTED)));
        assert_eq!(change(&changes, "retired_at").after, Some(json!(900)));

        let mut config = serde_json::Map::new();
        config.insert("theme".into(), json!("dark"));
        let (_, changes) = session_update_changes(
            Some(&session()),
            &db::SessionUpdateShape::Fields {
                name: "Front desk",
                config: &config,
                healthcheck_url: Some("https://hc.example.com/x"),
            },
            1,
        );
        assert_eq!(fields(&changes), vec!["config", "healthcheck_url"]);
    }

    #[test]
    fn session_info_heartbeats_are_not_audited() {
        assert!(!session_shape_is_audited(&db::SessionUpdateShape::Info {
            client_version: None,
            client_info: None,
            extend_key_expires_at: None
        }));
        assert!(session_shape_is_audited(&db::SessionUpdateShape::Delete));
        assert!(session_shape_is_audited(
            &db::SessionUpdateShape::ExtendKey {
                expires_at: 1,
                fingerprint: "fp",
            }
        ));
    }
}

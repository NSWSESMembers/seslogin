//! [`FakeDb`]'s kiosk sessions.

use seslogin::db;

use super::{FakeDb, kiosk_keys, unsupported};

impl db::SessionStore for FakeDb {
    async fn get_sessions<T: AsRef<str> + Sync>(
        &self,
        ids: &[T],
    ) -> db::Result<Vec<Option<db::Session>>> {
        let sessions = self.sessions.lock().unwrap();
        Ok(ids
            .iter()
            .map(|id| sessions.get(id.as_ref()).cloned())
            .collect())
    }
    async fn get_session_consistent(&self, id: &str) -> db::Result<Option<db::Session>> {
        Ok(self.sessions.lock().unwrap().get(id).cloned())
    }
    async fn list_sessions(&self, query: db::ListSessionsQuery) -> db::Result<Vec<db::Session>> {
        let db::ListSessionsQuery::ByLocation(location_id) = query;
        Ok(self
            .sessions
            .lock()
            .unwrap()
            .values()
            .filter(|s| s.active && s.location_id == location_id)
            .cloned()
            .collect())
    }
    async fn create_session(
        &self,
        location_id: &str,
        name: &str,
        config: &serde_json::Map<String, serde_json::Value>,
        healthcheck_url: Option<&str>,
        key: db::SessionKeyParams<'_>,
    ) -> db::Result<db::Session> {
        let mut sessions = self.sessions.lock().unwrap();
        let session = db::Session {
            id: format!("created-{}", sessions.len() + 1),
            name: name.to_string(),
            location_id: location_id.to_string(),
            active: true,
            last_contact: None,
            client_version: None,
            client_info: None,
            client_info_updated_at: None,
            config: config.clone(),
            healthcheck_url: healthcheck_url.map(str::to_string),
            key_fingerprint: Some(key.fingerprint.to_string()),
            key_expires_at: Some(key.expires_at),
            key_released_at: None,
            retired_at: None,
            version: 1,
            offline_alert: Default::default(),
            created_at: Some(0),
            updated_at: Some(0),
        };
        sessions.insert(session.id.clone(), session.clone());
        Ok(session)
    }
    /// The shapes that change what a kiosk shows, bumping `version` as the real
    /// implementation does. The heartbeat and reactivation shapes stay unsupported.
    async fn update_session(
        &self,
        id: &str,
        change: db::SessionUpdateShape<'_>,
    ) -> db::Result<Option<u64>> {
        let mut sessions = self.sessions.lock().unwrap();
        let Some(session) = sessions.get_mut(id) else {
            return Err(db::Error::NotFound(format!("session {id}")));
        };
        let old_fingerprint = session.key_fingerprint.clone();
        match change {
            db::SessionUpdateShape::Fields {
                name,
                config,
                healthcheck_url,
            } => {
                session.name = name.to_string();
                session.config = config.clone();
                session.healthcheck_url = healthcheck_url.map(str::to_string);
            }
            db::SessionUpdateShape::ReleaseKey { fingerprint } => {
                if session.key_fingerprint.as_deref() != Some(fingerprint) {
                    return Err(db::Error::NotFound(format!(
                        "session {id} no longer holds {fingerprint}"
                    )));
                }
                session.key_fingerprint = None;
                session.key_expires_at = None;
                session.key_released_at = Some(0);
            }
            // The same condition as the real conditional write; doesn't bump `version`.
            db::SessionUpdateShape::OfflineAlert {
                enabled,
                after_secs,
                user_ids,
            } => {
                if !session.active {
                    return Err(db::Error::NotFound(format!("session {id}")));
                }
                session.offline_alert = db::OfflineAlert {
                    enabled,
                    after_secs,
                    user_ids: user_ids.to_vec(),
                    alerted_last_contact: session.offline_alert.alerted_last_contact,
                };
                return Ok(None);
            }
            // The same conditions as the real conditional writes.
            db::SessionUpdateShape::OfflineAlerted { last_contact } => {
                if !session.active
                    || session.last_contact != Some(last_contact)
                    || session.offline_alert.alerted_last_contact.is_some()
                {
                    return Err(db::Error::NotFound(format!("session {id} moved on")));
                }
                session.offline_alert.alerted_last_contact = Some(last_contact);
                return Ok(None);
            }
            db::SessionUpdateShape::OfflineAlertCleared { last_contact } => {
                if session.offline_alert.alerted_last_contact != Some(last_contact) {
                    return Err(db::Error::NotFound(format!("session {id} moved on")));
                }
                session.offline_alert.alerted_last_contact = None;
                return Ok(None);
            }
            db::SessionUpdateShape::Delete => {
                session.active = false;
                session.key_fingerprint = None;
                session.key_expires_at = None;
            }
            db::SessionUpdateShape::Retire {
                reason,
                unusable_before,
            } => {
                // The same conditions as the real conditional write.
                let before = |t: Option<u64>| t.is_some_and(|t| t < unusable_before);
                let still_retirable = session.active
                    && match reason {
                        db::RetireReason::KeyReleased => before(session.key_released_at),
                        db::RetireReason::KeyExpired => {
                            session.key_fingerprint.is_some() && before(session.key_expires_at)
                        }
                        db::RetireReason::LegacyIdle => {
                            session.key_fingerprint.is_none()
                                && session.key_released_at.is_none()
                                && before(session.last_contact)
                        }
                    };
                if !still_retirable {
                    return Err(db::Error::NotFound(format!(
                        "session {id} is no longer retirable"
                    )));
                }
                session.active = false;
                session.key_fingerprint = None;
                session.key_expires_at = None;
                session.retired_at = Some(seslogin::clock::now_sec());
            }
            // The same conditions as the real conditional write; doesn't bump `version`.
            db::SessionUpdateShape::ExtendKey {
                expires_at,
                fingerprint,
            } => {
                if !session.active || session.key_fingerprint.as_deref() != Some(fingerprint) {
                    return Err(db::Error::NotFound(format!(
                        "session {id} no longer holds {fingerprint}"
                    )));
                }
                session.key_expires_at = Some(expires_at);
                return Ok(None);
            }
            db::SessionUpdateShape::Info { .. } => return unsupported(),
        }
        session.version += 1;
        let version = session.version;
        // Releasing, deleting and retiring drop the key: mirror it, as DynamoDB does.
        let unbound = old_fingerprint.filter(|_| session.key_fingerprint.is_none());
        drop(sessions);
        if let Some(fingerprint) = unbound {
            self.unbind_kiosk_key_shadow(&fingerprint, id);
        }
        Ok(Some(version))
    }
    /// All or nothing under every lock, with the real transaction's conditions.
    async fn bind_session_key(
        &self,
        bind: db::SessionKeyBind<'_>,
    ) -> db::Result<Result<db::SessionKeyBound, db::SessionKeyBindConflict>> {
        let mut keys = self.kiosk_keys.lock().unwrap();
        let mut sessions = self.sessions.lock().unwrap();
        if !keys
            .get(bind.key.fingerprint)
            .is_some_and(|k| k.version == bind.key_version && k.is_requested(bind.now))
        {
            return Ok(Err(db::SessionKeyBindConflict::Enrollment));
        }
        if let Some(r) = bind.release
            && !sessions.get(&r.id).is_some_and(|s| {
                s.key_fingerprint.as_deref() == Some(bind.key.fingerprint) && s.version == r.version
            })
        {
            return Ok(Err(db::SessionKeyBindConflict::Holder));
        }
        let old_key = match bind.target {
            db::SessionKeyTarget::Existing(existing) => {
                if !sessions
                    .get(&existing.id)
                    .is_some_and(|s| s.active && s.version == existing.version)
                {
                    return Ok(Err(db::SessionKeyBindConflict::Target));
                }
                let old = existing
                    .key_fingerprint
                    .as_deref()
                    .filter(|old| *old != bind.key.fingerprint);
                if let Some(old) = old
                    && keys.get(old).is_some_and(|k| {
                        k.session_id.is_some() && k.session_id.as_deref() != Some(&existing.id)
                    })
                {
                    return Ok(Err(db::SessionKeyBindConflict::Target));
                }
                old
            }
            db::SessionKeyTarget::New { .. } => None,
        };

        let released = bind.release.map(|r| {
            let s = sessions.get_mut(&r.id).unwrap();
            s.key_fingerprint = None;
            s.key_expires_at = None;
            s.key_released_at = Some(bind.now);
            s.version += 1;
            (s.id.clone(), s.version)
        });
        let session = match bind.target {
            db::SessionKeyTarget::New {
                location_id,
                name,
                config,
                healthcheck_url,
            } => db::Session {
                id: format!("created-{}", sessions.len() + 1),
                name: name.to_string(),
                location_id: location_id.to_string(),
                active: true,
                last_contact: None,
                client_version: None,
                client_info: None,
                client_info_updated_at: None,
                config: config.clone(),
                healthcheck_url: healthcheck_url.map(str::to_string),
                key_fingerprint: Some(bind.key.fingerprint.to_string()),
                key_expires_at: Some(bind.key.expires_at),
                key_released_at: None,
                retired_at: None,
                version: 1,
                offline_alert: Default::default(),
                created_at: Some(bind.now),
                updated_at: Some(bind.now),
            },
            db::SessionKeyTarget::Existing(existing) => {
                let mut s = sessions[&existing.id].clone();
                s.key_fingerprint = Some(bind.key.fingerprint.to_string());
                s.key_expires_at = Some(bind.key.expires_at);
                s.key_released_at = None;
                s.version += 1;
                s.updated_at = Some(bind.now);
                s
            }
        };
        sessions.insert(session.id.clone(), session.clone());
        if let (Some(old), db::SessionKeyTarget::Existing(existing)) = (old_key, bind.target) {
            kiosk_keys::unbind_row(&mut keys, old, &existing.id, bind.now);
        }
        let row = keys.get_mut(bind.key.fingerprint).unwrap();
        row.public_key = Some(bind.key.public_key.to_string());
        row.session_id = Some(session.id.clone());
        row.bound_at = Some(bind.now);
        row.requested_at = None;
        row.request_expires_at = None;
        row.version += 1;
        Ok(Ok(db::SessionKeyBound { session, released }))
    }
    /// One page holding every session, in id order.
    async fn scan_sessions(
        &self,
        _cursor: Option<db::ScanCursor>,
        _limit: i32,
    ) -> db::Result<db::ScanPage<db::Session>> {
        let mut rows: Vec<db::Session> = self.sessions.lock().unwrap().values().cloned().collect();
        rows.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(db::ScanPage {
            rows: rows.into_iter().map(Ok).collect(),
            next: None,
        })
    }
}

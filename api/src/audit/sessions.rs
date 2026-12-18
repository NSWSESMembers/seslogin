//! [`db::SessionStore`] for [`AuditingHandler`].

use crate::db::{self, AuditAction, AuditEntityType, ListSessionsQuery, Session};

use super::{
    AuditingHandler, Recorded, session_create_changes, session_label_after, session_rekey_changes,
    session_shape_is_audited, session_update_changes,
};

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

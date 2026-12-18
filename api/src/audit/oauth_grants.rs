//! Auditing for OAuth grants: what a write's diff shows, and [`db::OAuthGrantStore`] for
//! [`AuditingHandler`].

use tracing::warn;

use crate::db::{self, AuditAction, AuditEntityType, AuditFieldChange, OAuthGrant};

use super::{AuditingHandler, Fields, Recorded, creation, num, opt_text, removal, text};

pub(super) fn oauth_grant_fields(g: &OAuthGrant) -> Fields {
    Fields::default()
        .with("user_id", opt_text(g.user_id.as_deref()))
        .with("person_id", opt_text(g.person_id.as_deref()))
        .with("client_id", text(&g.client_id))
        .with("client_name", text(&g.client_name))
        .with("redirect_uri", text(&g.redirect_uri))
        .with("resource", text(&g.resource))
        .with("scope", text(&g.scope))
        .with("expires_at", num(g.expires_at))
}

pub(super) fn oauth_grant_create_changes(g: &OAuthGrant) -> Vec<AuditFieldChange> {
    creation(&oauth_grant_fields(g))
}

/// A revoked grant: who it was for and which app it was, not its secrets.
pub(super) fn oauth_grant_delete_changes(g: &OAuthGrant) -> Vec<AuditFieldChange> {
    removal(
        &Fields::default()
            .with("user_id", opt_text(g.user_id.as_deref()))
            .with("person_id", opt_text(g.person_id.as_deref()))
            .with("client_id", text(&g.client_id))
            .with("client_name", text(&g.client_name)),
    )
}

impl<D: db::Handler> db::OAuthGrantStore for AuditingHandler<D> {
    // ── Audited writes ────────────────────────────────────────────────────────

    async fn create_oauth_grant(&self, grant: &OAuthGrant) -> db::Result<()> {
        self.inner.create_oauth_grant(grant).await?;
        self.record_create(
            AuditEntityType::OAuthGrant,
            &grant.id,
            Some(grant.client_name.clone()),
            vec![],
            oauth_grant_create_changes(grant),
        )
        .await;
        Ok(())
    }

    async fn delete_oauth_grant(&self, id: &str) -> db::Result<()> {
        let existing = self.inner.get_oauth_grant(id).await;
        self.inner.delete_oauth_grant(id).await?;
        let (label, changes) = match existing {
            Ok(None) => return Ok(()),
            Ok(Some(grant)) => (
                Some(grant.client_name.clone()),
                oauth_grant_delete_changes(&grant),
            ),
            Err(e) => {
                warn!("audit: could not read OAuth grant {id} before deleting it: {e}");
                (None, vec![])
            }
        };
        self.record(Recorded {
            entity_type: AuditEntityType::OAuthGrant,
            entity_id: id,
            action: AuditAction::Delete,
            label,
            location_ids: vec![],
            changes,
        })
        .await;
        Ok(())
    }

    // ── Everything else: straight delegation ──────────────────────────────────

    async fn get_oauth_grant(&self, id: &str) -> db::Result<Option<OAuthGrant>> {
        self.inner.get_oauth_grant(id).await
    }

    async fn update_oauth_grant(
        &self,
        id: &str,
        change: db::OAuthGrantUpdateShape,
    ) -> db::Result<()> {
        self.inner.update_oauth_grant(id, change).await
    }

    async fn list_oauth_grants_by_user(&self, user_id: &str) -> db::Result<Vec<OAuthGrant>> {
        self.inner.list_oauth_grants_by_user(user_id).await
    }

    async fn list_oauth_grants_by_person(&self, person_id: &str) -> db::Result<Vec<OAuthGrant>> {
        self.inner.list_oauth_grants_by_person(person_id).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::test_support::*;

    #[test]
    fn oauth_grant_entries_carry_no_secrets() {
        let grant = OAuthGrant {
            id: "g1".into(),
            user_id: Some("u1".into()),
            person_id: None,
            client_id: "client".into(),
            client_name: "Claude".into(),
            redirect_uri: "https://claude.ai/cb".into(),
            resource: "https://x/mcp".into(),
            scope: "seslogin".into(),
            access_token_hash: "access-hash-secret".into(),
            access_expires_at: 5,
            refresh_token_hash: "refresh-hash-secret".into(),
            refresh_expires_at: 6,
            expires_at: 7,
            created_at: 1,
            last_used_at: None,
        };
        let all = [
            oauth_grant_create_changes(&grant),
            oauth_grant_delete_changes(&grant),
        ];
        for changes in &all {
            let json = serde_json::to_string(changes).unwrap();
            assert!(!json.contains("secret"), "{json}");
        }
        assert_eq!(fields(&all[1]), vec!["user_id", "client_id", "client_name"]);
        assert_eq!(change(&all[1], "client_name").after, None);
    }
}

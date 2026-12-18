//! Auditing for user tokens: what a write's diff shows, and [`db::UserTokenStore`] for
//! [`AuditingHandler`].

use crate::db::{self, AuditAction, AuditEntityType, AuditFieldChange};

use super::{AuditingHandler, Fields, Recorded, creation, num, text};

/// Neither the token nor its hash is listed — just whose it is and when it lapses.
pub(super) fn user_token_create_changes(t: &db::UserToken) -> Vec<AuditFieldChange> {
    creation(
        &Fields::default()
            .with("user_id", text(&t.user_id))
            .with("expires_at", num(t.expires_at)),
    )
}

impl<D: db::Handler> db::UserTokenStore for AuditingHandler<D> {
    // ── Audited writes ────────────────────────────────────────────────────────

    async fn create_user_token(
        &self,
        id: &str,
        token_hash: &str,
        user_id: &str,
        expires_at: u64,
    ) -> db::Result<db::UserToken> {
        let token = self
            .inner
            .create_user_token(id, token_hash, user_id, expires_at)
            .await?;
        let label = self.before_user(user_id).await.map(|u| u.email);
        self.record_create(
            AuditEntityType::UserToken,
            &token.id,
            label,
            vec![],
            user_token_create_changes(&token),
        )
        .await;
        Ok(token)
    }

    async fn delete_user_token(&self, id: &str) -> db::Result<()> {
        self.inner.delete_user_token(id).await?;
        self.record(Recorded {
            entity_type: AuditEntityType::UserToken,
            entity_id: id,
            action: AuditAction::Delete,
            label: None,
            location_ids: vec![],
            changes: vec![],
        })
        .await;
        Ok(())
    }

    // ── Everything else: straight delegation ──────────────────────────────────

    async fn get_user_token(&self, id: &str) -> db::Result<Option<db::UserToken>> {
        self.inner.get_user_token(id).await
    }

    async fn update_user_token(
        &self,
        id: &str,
        change: db::UserTokenUpdateShape,
    ) -> db::Result<()> {
        self.inner.update_user_token(id, change).await
    }

    async fn scan_user_tokens(
        &self,
        cursor: Option<db::ScanCursor>,
        limit: i32,
    ) -> db::Result<db::ScanPage<db::UserToken>> {
        self.inner.scan_user_tokens(cursor, limit).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::test_support::*;

    #[test]
    fn user_token_entries_carry_no_secrets() {
        let token = db::UserToken {
            id: "ut1".into(),
            token_hash: "user-token-hash-secret".into(),
            user_id: "u1".into(),
            created_at: 1,
            expires_at: 99,
            last_used_at: None,
        };
        let all = [user_token_create_changes(&token)];
        for changes in &all {
            let json = serde_json::to_string(changes).unwrap();
            assert!(!json.contains("secret"), "{json}");
        }
        assert_eq!(
            fields(&all[0]),
            vec!["user_id", "expires_at"],
            "user token entries are the user and the expiry only"
        );
    }
}

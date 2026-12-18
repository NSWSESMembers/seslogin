//! Auditing for API tokens: what a write's diff shows, and [`db::ApiTokenStore`] for
//! [`AuditingHandler`].

use crate::db::{self, ApiToken, AuditAction, AuditEntityType, AuditFieldChange};

use super::{
    AuditingHandler, Fields, Recorded, creation, diff, flag, num, opt_num, string_set, text,
};

/// `token_hash` is never listed.
pub(super) fn api_token_fields(t: &ApiToken) -> Fields {
    Fields::default()
        .with("name", text(&t.name))
        .with("location_grants", string_set(&t.location_grants))
        .with("read_only", flag(t.read_only))
        .with("expires_at", opt_num(t.expires_at))
        .with("created_by_user_id", text(&t.created_by_user_id))
        .with("revoked_at", opt_num(t.revoked_at))
}

pub(super) fn api_token_create_changes(t: &ApiToken) -> Vec<AuditFieldChange> {
    creation(&api_token_fields(t))
}

/// Whether `update_api_token` with this shape is audited. `TouchLastUsed` is not.
pub(super) fn api_token_shape_is_audited(shape: &db::ApiTokenUpdateShape<'_>) -> bool {
    !matches!(shape, db::ApiTokenUpdateShape::TouchLastUsed)
}

pub(super) fn api_token_update_changes(
    before: Option<&ApiToken>,
    shape: &db::ApiTokenUpdateShape<'_>,
    now: u64,
) -> Vec<AuditFieldChange> {
    let before = before.map(api_token_fields).unwrap_or_default();
    let mut after = before.clone();
    match shape {
        db::ApiTokenUpdateShape::Fields {
            name,
            location_grants,
            read_only,
            expires_at,
        } => {
            after.set("name", text(name));
            after.set("location_grants", string_set(location_grants));
            after.set("read_only", flag(*read_only));
            after.set("expires_at", opt_num(*expires_at));
        }
        db::ApiTokenUpdateShape::TouchLastUsed => {}
        db::ApiTokenUpdateShape::Revoke => {
            after.set("revoked_at", num(now));
        }
    }
    diff(&before, &after)
}

pub(super) fn api_token_label_after(
    before: Option<&ApiToken>,
    shape: &db::ApiTokenUpdateShape<'_>,
) -> Option<String> {
    match shape {
        db::ApiTokenUpdateShape::Fields { name, .. } => Some(name.to_string()),
        _ => before.map(|t| t.name.clone()),
    }
}

impl<D: db::Handler> db::ApiTokenStore for AuditingHandler<D> {
    async fn create_api_token(
        &self,
        id: &str,
        name: &str,
        token_hash: &str,
        location_grants: Vec<String>,
        read_only: bool,
        expires_at: Option<u64>,
        created_by_user_id: &str,
    ) -> db::Result<ApiToken> {
        let token = self
            .inner
            .create_api_token(
                id,
                name,
                token_hash,
                location_grants,
                read_only,
                expires_at,
                created_by_user_id,
            )
            .await?;
        self.record_create(
            AuditEntityType::ApiToken,
            &token.id,
            Some(token.name.clone()),
            vec![],
            api_token_create_changes(&token),
        )
        .await;
        Ok(token)
    }
    async fn update_api_token(
        &self,
        id: &str,
        change: db::ApiTokenUpdateShape<'_>,
    ) -> db::Result<()> {
        if !api_token_shape_is_audited(&change) {
            return self.inner.update_api_token(id, change).await;
        }
        let before = self.before("api token", id, self.inner.get_api_token(id).await);
        let changes = api_token_update_changes(before.as_ref(), &change, crate::clock::now_sec());
        let label = api_token_label_after(before.as_ref(), &change);
        self.inner.update_api_token(id, change).await?;
        self.record(Recorded {
            entity_type: AuditEntityType::ApiToken,
            entity_id: id,
            action: AuditAction::Update,
            label,
            location_ids: vec![],
            changes,
        })
        .await;
        Ok(())
    }
    async fn get_api_token(&self, id: &str) -> db::Result<Option<ApiToken>> {
        self.inner.get_api_token(id).await
    }
    async fn list_api_tokens(&self, filter: db::ListApiTokensFilter) -> db::Result<Vec<ApiToken>> {
        self.inner.list_api_tokens(filter).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::test_support::*;
    use serde_json::json;

    fn api_token() -> ApiToken {
        ApiToken {
            id: "t1".to_string(),
            name: "Reporting".to_string(),
            token_hash: "super-secret-hash".to_string(),
            location_grants: vec!["loc-a".to_string()],
            read_only: true,
            created_at: 1,
            created_by_user_id: "u1".to_string(),
            expires_at: None,
            revoked_at: None,
            last_used_at: None,
        }
    }

    #[test]
    fn api_token_changes_never_carry_the_hash() {
        let created = api_token_create_changes(&api_token());
        assert!(
            !serde_json::to_string(&created)
                .unwrap()
                .contains("secret-hash")
        );
        assert!(!fields(&created).contains(&"token_hash"));

        let revoked =
            api_token_update_changes(Some(&api_token()), &db::ApiTokenUpdateShape::Revoke, 500);
        assert_eq!(fields(&revoked), vec!["revoked_at"]);
        assert_eq!(change(&revoked, "revoked_at").after, Some(json!(500)));

        let edited = api_token_update_changes(
            Some(&api_token()),
            &db::ApiTokenUpdateShape::Fields {
                name: "Reporting",
                location_grants: vec!["loc-a".into(), "loc-b".into()],
                read_only: true,
                expires_at: Some(9),
            },
            500,
        );
        assert_eq!(fields(&edited), vec!["location_grants", "expires_at"]);
        assert!(!api_token_shape_is_audited(
            &db::ApiTokenUpdateShape::TouchLastUsed
        ));
    }
}

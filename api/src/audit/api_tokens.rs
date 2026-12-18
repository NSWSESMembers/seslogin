//! [`db::ApiTokenStore`] for [`AuditingHandler`].

use crate::db::{self, ApiToken, AuditAction, AuditEntityType};

use super::{
    AuditingHandler, Recorded, api_token_create_changes, api_token_label_after,
    api_token_shape_is_audited, api_token_update_changes,
};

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

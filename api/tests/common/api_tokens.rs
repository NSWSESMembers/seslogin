//! [`FakeDb`]'s API tokens.

use seslogin::db;

use super::FakeDb;

impl db::ApiTokenStore for FakeDb {
    async fn get_api_token(&self, id: &str) -> db::Result<Option<db::ApiToken>> {
        Ok(self.api_tokens.lock().unwrap().get(id).cloned())
    }
    async fn list_api_tokens(
        &self,
        filter: db::ListApiTokensFilter,
    ) -> db::Result<Vec<db::ApiToken>> {
        Ok(self
            .api_tokens
            .lock()
            .unwrap()
            .values()
            .filter(|t| matches!(filter, db::ListApiTokensFilter::All) || t.revoked_at.is_none())
            .cloned()
            .collect())
    }
    async fn create_api_token(
        &self,
        id: &str,
        name: &str,
        token_hash: &str,
        location_grants: Vec<String>,
        read_only: bool,
        expires_at: Option<u64>,
        created_by_user_id: &str,
    ) -> db::Result<db::ApiToken> {
        let token = db::ApiToken {
            id: id.to_string(),
            name: name.to_string(),
            token_hash: token_hash.to_string(),
            location_grants,
            read_only,
            created_at: seslogin::clock::now_sec(),
            created_by_user_id: created_by_user_id.to_string(),
            expires_at,
            revoked_at: None,
            last_used_at: None,
        };
        self.api_tokens
            .lock()
            .unwrap()
            .insert(id.to_string(), token.clone());
        Ok(token)
    }
    async fn update_api_token(
        &self,
        id: &str,
        change: db::ApiTokenUpdateShape<'_>,
    ) -> db::Result<()> {
        let mut tokens = self.api_tokens.lock().unwrap();
        let token = tokens
            .get_mut(id)
            .ok_or_else(|| db::Error::NotFound(id.to_string()))?;
        match change {
            db::ApiTokenUpdateShape::TouchLastUsed => {
                token.last_used_at = Some(seslogin::clock::now_sec());
            }
            db::ApiTokenUpdateShape::Fields {
                name,
                location_grants,
                read_only,
                expires_at,
            } => {
                token.name = name.to_string();
                token.location_grants = location_grants;
                token.read_only = read_only;
                token.expires_at = expires_at;
            }
            db::ApiTokenUpdateShape::Revoke => {
                token.revoked_at = Some(seslogin::clock::now_sec());
            }
        }
        Ok(())
    }
}

use crate::db::{self, ApiToken};

use super::Handler;

impl db::ApiTokenStore for Handler {
    async fn get_api_token(&self, _id: &str) -> db::Result<Option<ApiToken>> {
        Self::unsupported()
    }
    async fn list_api_tokens(&self, _filter: db::ListApiTokensFilter) -> db::Result<Vec<ApiToken>> {
        Self::unsupported()
    }
    async fn create_api_token(
        &self,
        _id: &str,
        _name: &str,
        _token_hash: &str,
        _location_grants: Vec<String>,
        _read_only: bool,
        _expires_at: Option<u64>,
        _created_by_user_id: &str,
    ) -> db::Result<ApiToken> {
        Self::unsupported()
    }
    async fn update_api_token(
        &self,
        _id: &str,
        _change: db::ApiTokenUpdateShape<'_>,
    ) -> db::Result<()> {
        Self::unsupported()
    }
}

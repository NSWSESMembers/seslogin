//! API tokens: the `api_token` table, one row per `slgn_` token. The row type, the
//! write shapes and [`ApiTokenStore`], the slice of the database that stores them.

use super::{HasID, Result};

#[derive(Clone, Debug, PartialEq)]
pub struct ApiToken {
    pub id: String,
    pub name: String,
    pub token_hash: String,
    pub location_grants: Vec<String>,
    pub read_only: bool,
    pub created_at: u64,
    pub created_by_user_id: String,
    pub expires_at: Option<u64>,
    pub revoked_at: Option<u64>,
    pub last_used_at: Option<u64>,
}

impl HasID for ApiToken {
    fn id(&self) -> &str {
        &self.id
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApiTokenUpdateShape<'a> {
    Fields {
        name: &'a str,
        location_grants: Vec<String>,
        read_only: bool,
        expires_at: Option<u64>,
    },
    TouchLastUsed,
    Revoke,
}

/// Which API tokens a listing should include. Revoked tokens have no `active`
/// attribute, so they are absent from `active-index` and only a scan finds them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListApiTokensFilter {
    ActiveOnly,
    All,
}

/// The `api_token` table: `slgn_` tokens for programmatic access. One of the domain traits
/// [`super::Handler`] is made of.
pub trait ApiTokenStore: Sync {
    /// Strongly consistent, so a token is verifiable the moment it's created.
    fn get_api_token(&self, id: &str) -> impl Future<Output = Result<Option<ApiToken>>> + Send;
    /// List API tokens. [`ListApiTokensFilter::ActiveOnly`] queries `active-index` and
    /// so cannot see revoked tokens; `All` scans, which is the only way to reach them.
    fn list_api_tokens(
        &self,
        filter: ListApiTokensFilter,
    ) -> impl Future<Output = Result<Vec<ApiToken>>> + Send;
    /// Caller supplies the id: it is embedded in the token (`slgn_<id>.<secret>`).
    #[allow(clippy::too_many_arguments)]
    fn create_api_token(
        &self,
        id: &str,
        name: &str,
        token_hash: &str,
        location_grants: Vec<String>,
        read_only: bool,
        expires_at: Option<u64>,
        created_by_user_id: &str,
    ) -> impl Future<Output = Result<ApiToken>> + Send;
    fn update_api_token(
        &self,
        id: &str,
        change: ApiTokenUpdateShape<'_>,
    ) -> impl Future<Output = Result<()>> + Send;
}

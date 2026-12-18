use crate::db;
use crate::db::ApiToken;

mod ephemeral_state;
mod kiosk_keys;

mod login_codes;
mod oauth_grants;
mod passkeys;

mod categories;
mod locations;
mod nitc_events;
mod nitc_groups;
mod people;
mod periods;
mod sessions;
mod trophies;
mod user_tokens;
mod users;

#[derive(Debug, Default, Clone, Copy)]
pub struct Handler;

impl Handler {
    pub fn new() -> Self {
        Self
    }

    fn unsupported<T>() -> db::Result<T> {
        Err(db::Error::Infrastructure(
            "mockdb operation not implemented".to_string(),
        ))
    }
}

impl db::Handler for Handler {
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

    async fn scan_user_tokens(
        &self,
        _cursor: Option<db::ScanCursor>,
        _limit: i32,
    ) -> db::Result<db::ScanPage<db::UserToken>> {
        Self::unsupported()
    }

    async fn list_test_pagination(
        &self,
        _page: db::ListTestPaginationPage,
    ) -> db::Result<Vec<db::TestPaginationRow>> {
        Self::unsupported()
    }

    async fn put_audit_entry(&self, _entry: &db::AuditEntry) -> db::Result<()> {
        Self::unsupported()
    }

    async fn list_audit_entries(
        &self,
        _query: db::ListAuditEntriesQuery,
    ) -> db::Result<Vec<db::AuditEntry>> {
        Self::unsupported()
    }
}

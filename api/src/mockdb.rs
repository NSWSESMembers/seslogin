use crate::db;

mod ephemeral_state;
mod kiosk_keys;

mod login_codes;
mod oauth_grants;
mod passkeys;

mod api_tokens;
mod audit_log;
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
}

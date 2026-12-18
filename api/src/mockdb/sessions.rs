use crate::db::{self, ListSessionsQuery, Session};

use super::Handler;

impl db::SessionStore for Handler {
    async fn get_sessions<T: AsRef<str> + Sync>(
        &self,
        _ids: &[T],
    ) -> db::Result<Vec<Option<Session>>> {
        Self::unsupported()
    }
    async fn get_session_consistent(&self, _id: &str) -> db::Result<Option<Session>> {
        Self::unsupported()
    }
    async fn list_sessions(&self, _query: ListSessionsQuery) -> db::Result<Vec<Session>> {
        Self::unsupported()
    }
    async fn create_session(
        &self,
        _location_id: &str,
        _name: &str,
        _config: &serde_json::Map<String, serde_json::Value>,
        _healthcheck_url: Option<&str>,
        _key: db::SessionKeyParams<'_>,
    ) -> db::Result<Session> {
        Self::unsupported()
    }
    async fn update_session(
        &self,
        _id: &str,
        _change: db::SessionUpdateShape<'_>,
    ) -> db::Result<Option<u64>> {
        Self::unsupported()
    }
    async fn bind_session_key(
        &self,
        _bind: db::SessionKeyBind<'_>,
    ) -> db::Result<Result<db::SessionKeyBound, db::SessionKeyBindConflict>> {
        Self::unsupported()
    }
    async fn scan_sessions(
        &self,
        _cursor: Option<db::ScanCursor>,
        _limit: i32,
    ) -> db::Result<db::ScanPage<Session>> {
        Self::unsupported()
    }
}

use crate::db;

use super::Handler;

impl db::LoginCodeStore for Handler {
    async fn put_login_code(
        &self,
        _email: &str,
        _code_hash: &str,
        _expires_at: u64,
        _now: u64,
        _min_interval: u64,
    ) -> db::Result<db::LoginCodePut> {
        Self::unsupported()
    }

    async fn count_login_code_attempt(
        &self,
        _email: &str,
        _now: u64,
        _max_attempts: u64,
    ) -> db::Result<db::LoginCodeAttempt> {
        Self::unsupported()
    }

    async fn take_login_code(&self, _email: &str, _code_hash: &str) -> db::Result<bool> {
        Self::unsupported()
    }
}

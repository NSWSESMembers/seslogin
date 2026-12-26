//! Auditing for email login codes: what a write's diff shows, and [`db::LoginCodeStore`] for
//! [`AuditingHandler`].

use crate::db;

use super::AuditingHandler;

impl<D: db::Handler> db::LoginCodeStore for AuditingHandler<D> {
    // ── Everything else: straight delegation ──────────────────────────────────

    async fn put_login_code(
        &self,
        email: &str,
        code_hash: &str,
        expires_at: u64,
        now: u64,
        min_interval: u64,
    ) -> db::Result<db::LoginCodePut> {
        self.inner
            .put_login_code(email, code_hash, expires_at, now, min_interval)
            .await
    }

    async fn count_login_code_attempt(
        &self,
        email: &str,
        now: u64,
        max_attempts: u64,
    ) -> db::Result<db::LoginCodeAttempt> {
        self.inner
            .count_login_code_attempt(email, now, max_attempts)
            .await
    }

    async fn take_login_code(&self, email: &str, code_hash: &str) -> db::Result<bool> {
        self.inner.take_login_code(email, code_hash).await
    }
}

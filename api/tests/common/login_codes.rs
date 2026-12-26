//! [`FakeDb`]'s email login codes. Each method yields before it starts, as a real request
//! does, so that callers polled together interleave.

use seslogin::db;

use super::FakeDb;

impl db::LoginCodeStore for FakeDb {
    async fn put_login_code(
        &self,
        email: &str,
        code_hash: &str,
        expires_at: u64,
        now: u64,
        min_interval: u64,
    ) -> db::Result<db::LoginCodePut> {
        tokio::task::yield_now().await;
        let mut codes = self.login_codes.lock().unwrap();
        let current = codes.get(email).cloned();
        if let Some(code) = &current
            && code.last_sent_at > now.saturating_sub(min_interval)
        {
            return Ok(db::LoginCodePut::TooSoon(code.clone()));
        }
        codes.insert(
            email.to_string(),
            db::LoginCode {
                email: email.to_string(),
                code_hash: code_hash.to_string(),
                expires_at,
                attempts: 0,
                last_sent_at: now,
            },
        );
        Ok(db::LoginCodePut::Stored { replaced: current })
    }

    async fn count_login_code_attempt(
        &self,
        email: &str,
        now: u64,
        max_attempts: u64,
    ) -> db::Result<db::LoginCodeAttempt> {
        tokio::task::yield_now().await;
        let mut codes = self.login_codes.lock().unwrap();
        Ok(match codes.get_mut(email) {
            None => db::LoginCodeAttempt::NoCode,
            Some(code) if now >= code.expires_at => db::LoginCodeAttempt::Expired(code.clone()),
            Some(code) if code.attempts >= max_attempts => db::LoginCodeAttempt::TooManyAttempts,
            Some(code) => {
                code.attempts += 1;
                db::LoginCodeAttempt::Counted(code.clone())
            }
        })
    }

    async fn take_login_code(&self, email: &str, code_hash: &str) -> db::Result<bool> {
        tokio::task::yield_now().await;
        let mut codes = self.login_codes.lock().unwrap();
        let matches = codes.get(email).is_some_and(|c| c.code_hash == code_hash);
        if matches {
            codes.remove(email);
        }
        Ok(matches)
    }
}

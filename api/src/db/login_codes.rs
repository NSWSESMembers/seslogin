//! Email login codes: the one-time codes emailed to sign a user in. The row types, the write shapes and
//! [`LoginCodeStore`], the slice of the database that stores them.

use super::Result;

#[derive(Clone, Debug, PartialEq)]
pub struct LoginCode {
    pub email: String,
    pub code_hash: String,
    pub expires_at: u64,
    pub attempts: u64,
    pub last_sent_at: u64,
}

/// What [`LoginCodeStore::put_login_code`] did.
#[derive(Clone, Debug, PartialEq)]
pub enum LoginCodePut {
    /// The code is stored, in place of `replaced` if the email had one.
    Stored { replaced: Option<LoginCode> },
    /// Nothing changed: this code was sent too recently to replace.
    TooSoon(LoginCode),
}

/// What [`LoginCodeStore::count_login_code_attempt`] found.
#[derive(Clone, Debug, PartialEq)]
pub enum LoginCodeAttempt {
    /// The attempt is counted, and is in this code's `attempts`. Compare the guess with
    /// this code only.
    Counted(LoginCode),
    /// The email has no code.
    NoCode,
    Expired(LoginCode),
    /// Every attempt this code allows has been made.
    TooManyAttempts,
}

/// The `login_code` table. One of the domain traits [`super::Handler`] is made of.
///
/// Each method checks and writes in one step, so the limits hold however many requests
/// arrive together. There is deliberately no plain read, delete or increment to build a
/// check out of. To redeem a code: count the attempt, compare the hash, then take the code.
pub trait LoginCodeStore: Sync {
    /// Store a code sent at `now`, with no attempts made, unless the email's last one was
    /// sent less than `min_interval` seconds ago. Only email a code that was stored.
    fn put_login_code(
        &self,
        email: &str,
        code_hash: &str,
        expires_at: u64,
        now: u64,
        min_interval: u64,
    ) -> impl Future<Output = Result<LoginCodePut>> + Send;

    /// Count an attempt at the email's code, if it is live at `now` and has had fewer than
    /// `max_attempts`. A code that can't be tried is left in place, so that the wait before
    /// the next one still applies.
    fn count_login_code_attempt(
        &self,
        email: &str,
        now: u64,
        max_attempts: u64,
    ) -> impl Future<Output = Result<LoginCodeAttempt>> + Send;

    /// Use up the email's code if it is still the one with `code_hash`. True for exactly one
    /// caller, and only that one may sign in.
    fn take_login_code(
        &self,
        email: &str,
        code_hash: &str,
    ) -> impl Future<Output = Result<bool>> + Send;
}

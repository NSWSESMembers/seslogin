//! Signing in to the admin site with an emailed code, and signing out.

use anyhow::Result;
use async_graphql::{Context, Object};
use std::sync::Arc;
use tracing::{info, warn};

use super::auth::{AuthGuard, AuthRequirement};
use crate::app::{App, HasDb, HasMail};
use crate::auth::{self, AuthInfo};
use crate::db::{self, LoginCodeAttempt, LoginCodePut, LoginCodeStore, UserStore, UserTokenStore};
use crate::mail::Handler as _;
use crate::metrics::events::{self, LoginMethod, LoginResult, LoginSite};

/// How long a code is valid.
const CODE_TTL_S: u64 = 10 * 60;
/// At most one code per email per this many seconds.
const RESEND_AFTER_S: u64 = 30;
/// Attempts allowed at a code.
const MAX_ATTEMPTS: u64 = 5;

/// `MutationRoot`'s fields for this module.
pub struct LoginMutation<A> {
    pub(super) app: Arc<A>,
}

#[Object]
impl<A: App + HasDb + HasMail + Send + Sync + 'static> LoginMutation<A> {
    /// Request an email login code. Always returns true to avoid email enumeration.
    /// Requires a valid Cloudflare Turnstile token.
    async fn request_auth_code(
        &self,
        ctx: &Context<'_>,
        email: String,
        turnstile_token: String,
    ) -> bool {
        use sha2::{Digest, Sha256};

        let remote_ip = ctx
            .data_opt::<super::ClientIp>()
            .and_then(|ip| ip.0.as_deref());
        // Logged normalised, as Tally sign-in logs it, so one filter finds both. The
        // lookups below still use the email as typed.
        let key = db::email_key(&email);
        match crate::turnstile::verify(&turnstile_token, remote_ip).await {
            Ok(true) => {}
            Ok(false) => {
                info!(email = %key, "Turnstile challenge failed for request_auth_code");
                return true;
            }
            Err(e) => {
                warn!(email = %key, "Turnstile error in request_auth_code: {:#}", e);
                return true;
            }
        }

        let lookup = self
            .app
            .db()
            .get_user_id_by_email(&email)
            .await
            .and_then(|ids| db::at_most_one(ids, || format!("Multiple users share email {email}")));
        let user_id = match lookup {
            Ok(Some(id)) => id,
            Ok(None) => {
                info!(email = %key, "request_auth_code: no user has this email");
                return true;
            }
            Err(e) => {
                warn!(email = %key, "DB error looking up user in request_auth_code: {:#}", e);
                return true;
            }
        };

        match self.app.db().get_users(&[&user_id]).await {
            Ok(users) => match users.into_iter().next().flatten() {
                Some(user) if user.enabled => {}
                _ => {
                    info!(
                        email = %key,
                        "request_auth_code: user disabled or missing id={}", user_id
                    );
                    return true;
                }
            },
            Err(e) => {
                warn!(
                    email = %key,
                    "DB error checking user enabled in request_auth_code: {:#}",
                    e
                );
                return true;
            }
        }

        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();

        let code = crate::nonce::generate_code(6);

        let code_hash = {
            let mut hasher = Sha256::new();
            hasher.update(code.as_bytes());
            hex::encode(hasher.finalize())
        };
        let put = self
            .app
            .db()
            .put_login_code(&email, &code_hash, now + CODE_TTL_S, now, RESEND_AFTER_S)
            .await;
        // A new code replaces the last one, so an earlier email's code stops working.
        let replaced_live_code = match put {
            Ok(LoginCodePut::Stored { replaced }) => replaced.is_some_and(|c| now < c.expires_at),
            Ok(LoginCodePut::TooSoon(last)) => {
                info!(
                    email = %key, user_id = %user_id,
                    last_sent_secs_ago = now.saturating_sub(last.last_sent_at),
                    "Rate limit hit for request_auth_code"
                );
                return true;
            }
            Err(e) => {
                warn!(email = %key, "Failed to store login code: {:#}", e);
                return true;
            }
        };

        // log only in debug builds to avoid putting codes in production logs
        #[cfg(debug_assertions)]
        info!("Email login code for email={}: {}", email, code);

        let subject = "Your SESLogin login code";
        let body = format!(
            "Your login code is: {}\n\nThis code expires in 10 minutes. Do not share it.\n\nIf you did not request this code, you can ignore this email.",
            code
        );

        match self
            .app
            .mail()
            .send_plain_text(crate::mail::EmailKind::LoginCode, &email, subject, &body)
            .await
        {
            Ok(()) => info!(
                email = %key, user_id = %user_id, replaced_live_code,
                "Sent login code to {}", email
            ),
            Err(e) => warn!(
                email = %key, user_id = %user_id,
                "Failed to send login code email to {}: {:#}", email, e
            ),
        }

        true
    }

    /// Verify an email login code and return an opaque session token on success.
    async fn verify_auth_code(&self, email: String, code: String) -> Option<String> {
        let outcome = self.redeem_login_code(&email, &code).await;
        events::note_login(LoginSite::Admin, LoginMethod::Code, &outcome);
        // Every failure looks the same from outside.
        outcome.ok()?.ok()
    }

    /// Revoke the current user's opaque session token (no-op when not signed in with one).
    #[graphql(guard = "AuthGuard::new(AuthRequirement::User)")]
    async fn logout(&self, ctx: &Context<'_>) -> Result<bool> {
        if let Some(AuthInfo::User {
            token_id: Some(token_id),
            ..
        }) = ctx.data_opt::<AuthInfo>()
        {
            self.app.db().delete_user_token(token_id).await?;
        }
        Ok(true)
    }
}

/// A login couldn't be checked, for a reason already logged.
struct LoginFailed;

impl<A: App + HasDb> LoginMutation<A> {
    /// Redeem an emailed code for a user token, or say why it was refused.
    async fn redeem_login_code(
        &self,
        email: &str,
        code: &str,
    ) -> Result<Result<String, LoginResult>, LoginFailed> {
        use sha2::{Digest, Sha256};

        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();

        // Logged normalised, as in request_auth_code.
        let key = db::email_key(email);
        let attempt = self
            .app
            .db()
            .count_login_code_attempt(email, now, MAX_ATTEMPTS)
            .await;
        let record = match attempt {
            Ok(LoginCodeAttempt::Counted(record)) => record,
            Ok(LoginCodeAttempt::NoCode) => {
                info!(email = %key, "verify_auth_code: no code for email={}", email);
                return Ok(Err(LoginResult::NoCode));
            }
            Ok(LoginCodeAttempt::Expired(record)) => {
                info!(
                    email = %key, expired_secs_ago = now - record.expires_at,
                    "verify_auth_code: expired code for email={}", email
                );
                return Ok(Err(LoginResult::CodeExpired));
            }
            Ok(LoginCodeAttempt::TooManyAttempts) => {
                info!(email = %key, "verify_auth_code: too many attempts for email={}", email);
                return Ok(Err(LoginResult::TooManyAttempts));
            }
            Err(e) => {
                warn!(email = %key, "DB error in verify_auth_code: {:#}", e);
                return Err(LoginFailed);
            }
        };

        let expected_hash = {
            let mut hasher = Sha256::new();
            hasher.update(code.as_bytes());
            hex::encode(hasher.finalize())
        };

        if record.code_hash != expected_hash {
            info!(
                email = %key, attempt = record.attempts, max_attempts = MAX_ATTEMPTS,
                "verify_auth_code: wrong code for email={}", email
            );
            return Ok(Err(LoginResult::WrongCode));
        }

        match self.app.db().take_login_code(email, &expected_hash).await {
            Ok(true) => {}
            Ok(false) => {
                info!(email = %key, "verify_auth_code: code already used for email={}", email);
                return Ok(Err(LoginResult::NoCode));
            }
            Err(e) => {
                warn!(email = %key, "DB error using up code in verify_auth_code: {:#}", e);
                return Err(LoginFailed);
            }
        }

        let lookup = self
            .app
            .db()
            .get_user_id_by_email(email)
            .await
            .and_then(|ids| db::at_most_one(ids, || format!("Multiple users share email {email}")));
        let user_id = match lookup {
            Ok(Some(id)) => id,
            Ok(None) => {
                warn!(email = %key, "verify_auth_code: user not found for email={}", email);
                return Ok(Err(LoginResult::NoAccount));
            }
            Err(e) => {
                warn!(email = %key, "DB error fetching user in verify_auth_code: {:#}", e);
                return Err(LoginFailed);
            }
        };

        match self.app.db().get_users(&[&user_id]).await {
            Ok(users) => match users.into_iter().next().flatten() {
                Some(user) if user.enabled => {}
                _ => {
                    info!(email = %key, "verify_auth_code: user disabled or missing id={}", user_id);
                    return Ok(Err(LoginResult::NoAccount));
                }
            },
            Err(e) => {
                warn!(
                    email = %key,
                    "DB error checking user enabled in verify_auth_code: {:#}",
                    e
                );
                return Err(LoginFailed);
            }
        }

        match auth::issue_user_token(&*self.app, &user_id).await {
            Ok(token) => {
                info!(email = %key, user_id = %user_id, "Issued user token for user_id={}", user_id);
                Ok(Ok(token))
            }
            Err(e) => {
                warn!(email = %key, "Failed to issue user token: {:#}", e);
                Err(LoginFailed)
            }
        }
    }
}

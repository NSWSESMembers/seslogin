//! The GraphQL surface of Tally sign-in ([`crate::tally_sign_in`]): the
//! unauthenticated fields the sign-in page (`web/src/tally/`) calls.
//!
//! - `tallySignInRequest(clientId, redirectUri)` checks the link the app opened the
//!   page with, before anyone types an email.
//! - `requestTallySignInCode(email, turnstileToken)` emails a code, if that email
//!   can sign in; it answers `true` either way.
//! - `completeTallySignIn(...)` redeems the code and returns the URL to send the
//!   browser back to the app with an authorization code.
//! - `completeTallyPasskeySignIn(...)` does the same for a passkey, after the page
//!   has had a challenge from `beginPasskeyLogin` (shared with the admin login).
//! - `redeemTallySignInCode(...)` redeems a code too, but may answer with a ticket
//!   to save a passkey with first (`beginTallyPasskeyRegistration`,
//!   `finishTallyPasskeyRegistration`), then exchange for the redirect
//!   (`continueTallySignIn`). The page uses it; `completeTallySignIn` stays for a
//!   page loaded before it existed.

use anyhow::Result;
use async_graphql::{Context, Object, SimpleObject};
use std::marker::PhantomData;
use std::sync::Arc;
use tracing::{info, warn};

use super::ClientIp;
use super::auth::require_not_oauth_grant;
use super::error::ApiError;
use super::passkeys::PasskeyChallenge;
use crate::app::{App, HasDb, HasMail};
use crate::oauth_clients::Client;
use crate::tally_sign_in::{self, AuthorizationRequest};

/// The consent screen's answer for a member sign-in client: it signs in elsewhere.
pub(crate) fn member_sign_in_client(client: &Client) -> anyhow::Error {
    ApiError::bad_request(format!(
        "{} has its own sign-in and can't be connected here",
        client.client_name
    ))
    .into()
}

/// What the sign-in page shows about the app that opened it.
#[derive(SimpleObject, Clone, Debug)]
pub struct TallySignInRequest {
    pub client_name: String,
    /// A development build, redirecting to the Expo server on a developer's machine.
    /// Only a developer account can finish signing in to one.
    pub is_development_build: bool,
}

pub(super) fn sign_in_request<A: App>(
    app: &A,
    client_id: &str,
    redirect_uri: &str,
) -> Result<TallySignInRequest> {
    let checked = tally_sign_in::check_client(app, client_id, redirect_uri)?;
    Ok(TallySignInRequest {
        client_name: checked.client.client_name,
        is_development_build: checked.is_development_build,
    })
}

/// Where redeeming a code leads: back to the app (`redirectUrl`), or first to an
/// offer to save a passkey (`passkeyTicket`, for `beginTallyPasskeyRegistration`,
/// `finishTallyPasskeyRegistration` and `continueTallySignIn`). Exactly one is set.
#[derive(SimpleObject, Clone, Debug)]
pub struct TallySignInStep {
    pub redirect_url: Option<String>,
    pub passkey_ticket: Option<String>,
}

impl From<tally_sign_in::SignInStep> for TallySignInStep {
    fn from(step: tally_sign_in::SignInStep) -> Self {
        match step {
            tally_sign_in::SignInStep::Redirect(url) => Self {
                redirect_url: Some(url),
                passkey_ticket: None,
            },
            tally_sign_in::SignInStep::OfferPasskey { ticket } => Self {
                redirect_url: None,
                passkey_ticket: Some(ticket),
            },
        }
    }
}

/// Email a code unless Turnstile fails. Always `true`, so the answer says nothing
/// about the email.
pub(super) async fn request_code<A: HasDb + HasMail>(
    ctx: &Context<'_>,
    app: &A,
    email: &str,
    turnstile_token: &str,
) -> bool {
    let remote_ip = ctx.data_opt::<ClientIp>().and_then(|ip| ip.0.as_deref());
    let key = crate::db::email_key(email);
    match crate::turnstile::verify(turnstile_token, remote_ip).await {
        Ok(true) => {}
        Ok(false) => {
            info!(email = %key, "Turnstile challenge failed for requestTallySignInCode");
            return true;
        }
        Err(e) => {
            warn!(email = %key, "Turnstile error in requestTallySignInCode: {e:#}");
            return true;
        }
    }
    if let Err(e) = tally_sign_in::send_code(app, email).await {
        warn!(email = %key, "requestTallySignInCode failed: {e:#}");
    }
    true
}

pub(super) async fn complete<A: App + HasDb + HasMail>(
    app: &A,
    email: &str,
    code: &str,
    request: AuthorizationRequest,
) -> Result<String> {
    tally_sign_in::complete(app, email, code, request).await
}

/// `QueryRoot`'s fields for this module.
pub struct TallySignInQuery<A>(pub(super) PhantomData<A>);

#[Object]
impl<A: App + HasDb + Send + Sync + 'static> TallySignInQuery<A> {
    /// Check the link the Tally sign-in page was opened with: a member sign-in client
    /// and one of its redirects. Needs no sign-in.
    async fn tally_sign_in_request(
        &self,
        ctx: &Context<'_>,
        client_id: String,
        redirect_uri: String,
    ) -> Result<TallySignInRequest> {
        let app = ctx.data_unchecked::<Arc<A>>();
        sign_in_request(&**app, &client_id, &redirect_uri)
    }
}

/// `MutationRoot`'s fields for this module.
pub struct TallySignInMutation<A> {
    pub(super) app: Arc<A>,
}

#[Object]
impl<A: App + HasDb + HasMail + Send + Sync + 'static> TallySignInMutation<A> {
    /// Email a Tally sign-in code, if that email can sign in to Tally (see
    /// `tally_sign_in`). Always returns true to avoid email enumeration. Requires a
    /// valid Cloudflare Turnstile token.
    async fn request_tally_sign_in_code(
        &self,
        ctx: &Context<'_>,
        email: String,
        turnstile_token: String,
    ) -> bool {
        request_code(ctx, &*self.app, &email, &turnstile_token).await
    }

    /// Redeem a Tally sign-in code and authorize the app that opened the sign-in page,
    /// returning the URL (its redirect, with `code` and `state`) to send the browser
    /// to. Fails the same way for any wrong, expired or used-up code.
    async fn complete_tally_sign_in(
        &self,
        email: String,
        code: String,
        request: crate::tally_sign_in::AuthorizationRequest,
    ) -> Result<String> {
        complete(&*self.app, &email, &code, request).await
    }

    /// Redeem a Tally sign-in code. With `canSavePasskey` (the browser can make a
    /// passkey), someone with no passkey yet is offered one first: the answer is a
    /// `passkeyTicket` instead of the `redirectUrl`. Fails as `completeTallySignIn`
    /// does for a wrong code.
    async fn redeem_tally_sign_in_code(
        &self,
        email: String,
        code: String,
        request: crate::tally_sign_in::AuthorizationRequest,
        can_save_passkey: bool,
    ) -> Result<TallySignInStep> {
        crate::tally_sign_in::redeem(&*self.app, &email, &code, request, can_save_passkey)
            .await
            .map(Into::into)
    }

    /// Start saving a passkey with a sign-in ticket from `redeemTallySignInCode`:
    /// the user's who signed in, else the member's. Returns the options for
    /// `navigator.credentials.create`.
    async fn begin_tally_passkey_registration(
        &self,
        ctx: &Context<'_>,
        ticket: String,
    ) -> Result<PasskeyChallenge> {
        require_not_oauth_grant(ctx, "Adding a passkey")?;
        let webauthn = ctx.data_unchecked::<Arc<webauthn_rs::prelude::Webauthn>>();
        let challenge =
            crate::tally_sign_in::begin_passkey_registration(&*self.app, webauthn, &ticket).await?;
        Ok(PasskeyChallenge {
            challenge_id: challenge.challenge_id,
            options_json: challenge.options_json,
        })
    }

    /// Finish saving a passkey with a sign-in ticket. The ticket still has to be
    /// exchanged with `continueTallySignIn`.
    async fn finish_tally_passkey_registration(
        &self,
        ctx: &Context<'_>,
        ticket: String,
        challenge_id: String,
        credential_json: String,
    ) -> Result<bool> {
        require_not_oauth_grant(ctx, "Adding a passkey")?;
        let webauthn = ctx.data_unchecked::<Arc<webauthn_rs::prelude::Webauthn>>();
        crate::tally_sign_in::finish_passkey_registration(
            &*self.app,
            webauthn,
            &ticket,
            &challenge_id,
            &credential_json,
        )
        .await?;
        Ok(true)
    }

    /// Exchange a sign-in ticket for the URL to send the browser back to the app
    /// with, as `completeTallySignIn` returns. Uses the ticket up.
    async fn continue_tally_sign_in(&self, ticket: String) -> Result<String> {
        crate::tally_sign_in::continue_sign_in(&*self.app, &ticket).await
    }

    /// Sign in to Tally with a passkey: verify the assertion for a challenge from
    /// `beginPasskeyLogin` and authorize the app that opened the sign-in page as the
    /// passkey's owner, returning the URL to send the browser to as
    /// `completeTallySignIn` does. A user's passkey signs in as the member that
    /// user's email would.
    async fn complete_tally_passkey_sign_in(
        &self,
        ctx: &Context<'_>,
        challenge_id: String,
        credential_json: String,
        request: crate::tally_sign_in::AuthorizationRequest,
    ) -> Result<String> {
        let webauthn = ctx.data_unchecked::<Arc<webauthn_rs::prelude::Webauthn>>();
        crate::tally_sign_in::complete_with_passkey(
            &*self.app,
            webauthn,
            &challenge_id,
            &credential_json,
            request,
        )
        .await
    }
}

//! The GraphQL surface of the member settings page ([`crate::member_settings`]):
//! fields that need no credentials, because the page's `slms_` token travels as an
//! argument and authorises exactly one member's settings.
//!
//! - `memberSettings(token)` reads them; an unusable token fails with
//!   `UNAUTHENTICATED`, which the page answers by going to the sign-in page.
//! - `requestMemberSettingsCode(email, turnstileToken)` emails a sign-in code, if
//!   that email signs a member in; it answers `true` either way.
//! - `signInToMemberSettings(email, code)` redeems it for a token.
//! - `updateMemberSettings(token, signedInReminders, badgeEmails)` saves a change;
//!   a setting left out is left as it is.
//! - `signOutOfMemberSettings(token)` ends a token.

use anyhow::Result;
use async_graphql::{Context, Object, SimpleObject};
use std::marker::PhantomData;
use std::sync::Arc;
use tracing::{info, warn};

use super::ClientIp;
use super::error::{ApiError, ErrorCode};
use crate::app::{App, HasDb, HasMail};
use crate::audit::{self, Actor, AuditContext};
use crate::db::{self, PersonStore};
use crate::member_settings::{self, ResolveError};

/// A member's own settings, as their settings page shows them.
#[derive(SimpleObject, Clone, Debug)]
pub struct MemberSettings {
    pub first_name: String,
    pub last_name: String,
    /// The email SESLogin has for them (their service email, from the SES directory).
    pub email: Option<String>,
    /// Whether they get an email when they've forgotten to sign out.
    pub signed_in_reminders: bool,
    /// Whether they get an email when they earn a badge or take a trophy, should
    /// one of their units send them.
    pub badge_emails: bool,
}

impl From<&db::Person> for MemberSettings {
    fn from(p: &db::Person) -> Self {
        Self {
            first_name: p.first_name.clone(),
            last_name: p.last_name.clone(),
            email: p.email.clone(),
            signed_in_reminders: p.signed_in_reminders_off_at.is_none(),
            badge_emails: p.badge_emails_off_at.is_none(),
        }
    }
}

/// The member a token is for, or an `UNAUTHENTICATED` error.
async fn resolve<A: HasDb>(app: &A, token: &str) -> Result<db::Person> {
    member_settings::resolve_token(app.db(), token)
        .await
        .map_err(|e| match e {
            ResolveError::Invalid => {
                ApiError::new(ErrorCode::Unauthenticated, e.to_string()).into()
            }
            ResolveError::Db(e) => anyhow::Error::new(e).context("verifying member settings link"),
        })
}

pub(super) async fn settings<A: HasDb>(app: &A, token: &str) -> Result<MemberSettings> {
    Ok(MemberSettings::from(&resolve(app, token).await?))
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
    let key = db::email_key(email);
    match crate::turnstile::verify(turnstile_token, remote_ip).await {
        Ok(true) => {}
        Ok(false) => {
            info!(email = %key, "Turnstile challenge failed for requestMemberSettingsCode");
            return true;
        }
        Err(e) => {
            warn!(email = %key, "Turnstile error in requestMemberSettingsCode: {e:#}");
            return true;
        }
    }
    if let Err(e) = member_settings::send_code(app, email).await {
        warn!(email = %key, "requestMemberSettingsCode failed: {e:#}");
    }
    true
}

pub(super) async fn sign_in<A: HasDb>(app: &A, email: &str, code: &str) -> Result<String> {
    member_settings::sign_in(app.db(), email, code)
        .await?
        .ok_or_else(|| ApiError::bad_request("That code is wrong or has expired").into())
}

pub(super) async fn update<A: HasDb>(
    app: &A,
    token: &str,
    signed_in_reminders: Option<bool>,
    badge_emails: Option<bool>,
) -> Result<MemberSettings> {
    let mut person = resolve(app, token).await?;
    // The request carried no credentials, so a change is recorded as the member the
    // token is for.
    let audit_context = || {
        AuditContext::new(
            Actor::Member {
                person_id: person.id.clone(),
                via: Some(member_settings::AUDIT_VIA.to_string()),
            },
            audit::current_ip(),
        )
    };
    if let Some(on) = signed_in_reminders {
        let off_at = turned_off_at(on, person.signed_in_reminders_off_at);
        if off_at != person.signed_in_reminders_off_at {
            audit::scope(
                audit_context(),
                app.db().update_person(
                    &person.id,
                    db::PersonUpdateShape::SignedInReminders { off_at },
                ),
            )
            .await?;
            info!(
                person_id = %person.id, signed_in_reminders = on,
                "member settings: signed-in reminders changed"
            );
        }
        person.signed_in_reminders_off_at = off_at;
    }
    if let Some(on) = badge_emails {
        let off_at = turned_off_at(on, person.badge_emails_off_at);
        if off_at != person.badge_emails_off_at {
            audit::scope(
                audit_context(),
                app.db()
                    .update_person(&person.id, db::PersonUpdateShape::BadgeEmails { off_at }),
            )
            .await?;
            info!(
                person_id = %person.id, badge_emails = on,
                "member settings: badge emails changed"
            );
        }
        person.badge_emails_off_at = off_at;
    }
    Ok(MemberSettings::from(&person))
}

/// The stored "turned off at" for a setting the member wants `on`: `None` when on,
/// else when it was turned off, keeping the original time if it already was.
fn turned_off_at(on: bool, current: Option<u64>) -> Option<u64> {
    if on {
        None
    } else {
        Some(current.unwrap_or_else(crate::clock::now_sec))
    }
}

pub(super) async fn sign_out<A: HasDb>(app: &A, token: &str) -> Result<bool> {
    member_settings::revoke_token(app.db(), token).await?;
    Ok(true)
}

/// `QueryRoot`'s fields for this module.
pub struct MemberSettingsQuery<A>(pub(super) PhantomData<A>);

#[Object]
impl<A: App + HasDb + Send + Sync + 'static> MemberSettingsQuery<A> {
    /// A member's own settings, for their member settings page, by the `slms_` token
    /// from a reminder email or from signing in with a code. Needs no sign-in: the
    /// token is the credential, and fails with `UNAUTHENTICATED` once it has expired.
    async fn member_settings(&self, ctx: &Context<'_>, token: String) -> Result<MemberSettings> {
        let app = ctx.data_unchecked::<Arc<A>>();
        settings(&**app, &token).await
    }
}

/// `MutationRoot`'s fields for this module.
pub struct MemberSettingsMutation<A> {
    pub(super) app: Arc<A>,
}

#[Object]
impl<A: App + HasDb + HasMail + Send + Sync + 'static> MemberSettingsMutation<A> {
    /// Email a member settings sign-in code, if exactly one member has that email
    /// (see `member_settings`). Always returns true to avoid email enumeration.
    /// Requires a valid Cloudflare Turnstile token.
    async fn request_member_settings_code(
        &self,
        ctx: &Context<'_>,
        email: String,
        turnstile_token: String,
    ) -> bool {
        request_code(ctx, &*self.app, &email, &turnstile_token).await
    }

    /// Redeem a member settings sign-in code for an `slms_` token to the member's
    /// settings page. Fails the same way for any wrong, expired or used-up code.
    async fn sign_in_to_member_settings(&self, email: String, code: String) -> Result<String> {
        sign_in(&*self.app, &email, &code).await
    }

    /// Change a member's own settings, by the `slms_` token for their settings page.
    /// Each setting left out is left as it is.
    async fn update_member_settings(
        &self,
        token: String,
        signed_in_reminders: Option<bool>,
        badge_emails: Option<bool>,
    ) -> Result<MemberSettings> {
        update(&*self.app, &token, signed_in_reminders, badge_emails).await
    }

    /// End an `slms_` token, signing out of the member settings page. Always true.
    async fn sign_out_of_member_settings(&self, token: String) -> Result<bool> {
        sign_out(&*self.app, &token).await
    }
}

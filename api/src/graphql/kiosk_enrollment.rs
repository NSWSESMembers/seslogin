//! Setting up a kiosk's computer from the QR code it shows.

use super::auth::{AuthGuard, AuthRequirement, require_location_access};
use super::sessions::{KioskRealtimeToken, Session};
use crate::app::App;
use crate::app::HasDb;
use crate::app::HasRealtime;
use crate::db::{KioskKeyStore, SessionStore};
use crate::realtime::Handler as _;
use anyhow::Result;
use anyhow::anyhow;
use async_graphql::Context;
use async_graphql::Object;
use std::marker::PhantomData;
use std::sync::Arc;

/// A device asking to be set up as a kiosk, surfaced to the admin SessionEnroll page so
/// it can confirm the device is still waiting, and say what it is now, before showing
/// the form.
pub struct PendingEnrollmentKey<A: App + HasDb + Send + Sync> {
    fingerprint: String,
    expires_at: u64,
    version: u64,
    current_kiosk: Option<Session<A>>,
}

#[Object]
impl<A: App + HasDb + Send + Sync + 'static> PendingEnrollmentKey<A> {
    async fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    /// When the device stops asking, unless it publishes its key again.
    async fn expires_at(&self) -> i64 {
        self.expires_at as i64
    }

    /// The device key's version: pass it back as `bindKioskDevice`'s
    /// `expectedKeyVersion`, so a page left open after someone else set the device up
    /// can't move it again.
    async fn version(&self) -> i64 {
        self.version as i64
    }

    /// The kiosk this computer is now, if it is one at a location you can see. A
    /// computer that is a kiosk you can't see reads as no kiosk: scanning a QR code is
    /// not a lookup tool for another location's kiosks.
    async fn current_kiosk(&self) -> Option<&Session<A>> {
        self.current_kiosk.as_ref()
    }
}

/// `QueryRoot`'s fields for this module.
pub struct KioskEnrollmentQuery<A>(pub(super) PhantomData<A>);

#[Object]
impl<A: App + HasDb + HasRealtime + Send + Sync + 'static> KioskEnrollmentQuery<A> {
    /// A signed Ably token request, subscribe-only, for the enrollment channel
    /// (`kiosk-enroll:<db_prefix>:<fingerprint>`) of a kiosk waiting to be
    /// enrolled, so it is told `enrollment.completed` instead of polling.
    ///
    /// Unauthenticated — the kiosk has no credentials yet. The fingerprint is
    /// derived server-side from the validated `publicKey` (never accepted from
    /// the caller), and a live pending enrollment for it must exist (i.e. the
    /// kiosk has already called `submitEnrollmentKey`), otherwise this errors.
    /// That gate stops anyone minting Ably tokens for arbitrary channels: you can
    /// only get one for a key that has a live pending enrollment, and it grants
    /// only the content-free signal for that one key.
    ///
    /// `None` means realtime is disabled server-side; the kiosk should poll.
    async fn enrollment_realtime_token(
        &self,
        ctx: &Context<'_>,
        public_key: String,
    ) -> Result<Option<KioskRealtimeToken>> {
        let (_, fingerprint) = crate::session_key::validate_public_key_spki_b64(&public_key)
            .map_err(|e| anyhow!("Invalid public key: {e:#}"))?;
        let app = ctx.data_unchecked::<Arc<A>>();
        let now = crate::clock::now_sec();
        crate::session_key::pending_request_expiry(app.db(), &fingerprint, now)
            .await?
            .ok_or_else(|| anyhow!("No pending enrollment for this key"))?;
        let token = app
            .realtime()
            .enrollment_token_request(&fingerprint)
            .await?;
        Ok(token.map(|t| KioskRealtimeToken {
            channel: t.channel,
            session_channel: t.session_channel,
            token_request: t.token_request.into(),
        }))
    }

    /// Look up a device asking to be set up as a kiosk, by its key fingerprint (from the
    /// QR code). Returns `None` if it never asked or has stopped — the admin
    /// SessionEnroll page uses this to tell the operator to rescan.
    #[graphql(guard = "AuthGuard::new(AuthRequirement::User)")]
    async fn pending_enrollment_key(
        &self,
        ctx: &Context<'_>,
        fingerprint: String,
    ) -> Result<Option<PendingEnrollmentKey<A>>> {
        let app = ctx.data_unchecked::<Arc<A>>().clone();
        let now = crate::clock::now_sec();
        let row = app
            .db()
            .get_kiosk_key(&fingerprint)
            .await?
            .filter(|row| row.is_requested(now));
        let Some(row) = row else {
            // Only the old record says it's asking (and logs that as drift). It can't be
            // bound, but the page says so when the admin tries rather than claiming the
            // device has stopped asking.
            let expires_at =
                crate::session_key::pending_request_expiry(app.db(), &fingerprint, now).await?;
            return Ok(expires_at.map(|expires_at| PendingEnrollmentKey {
                fingerprint,
                expires_at,
                version: 0,
                current_kiosk: None,
            }));
        };
        let current_kiosk = match row.session_id.as_deref() {
            Some(id) => app.db().get_session_consistent(id).await?.filter(|s| {
                s.is_live()
                    && s.key_fingerprint.as_deref() == Some(fingerprint.as_str())
                    && require_location_access(ctx, &s.location_id).is_ok()
            }),
            None => None,
        };
        Ok(Some(PendingEnrollmentKey {
            expires_at: row.request_expires_at.unwrap_or(0),
            version: row.version,
            current_kiosk: current_kiosk.map(Session::new),
            fingerprint,
        }))
    }
}

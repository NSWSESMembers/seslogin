//! Setting up a kiosk's computer from the QR code it shows.

use anyhow::{Result, anyhow};
use async_graphql::{Context, ID, InputObject, Object, OneofObject};
use std::marker::PhantomData;
use std::sync::Arc;
use tracing::info;

use super::auth::{
    AuthGuard, AuthRequirement, require_location_access, require_location_write_access,
    require_not_oauth_grant, require_writable,
};
use super::error::{ApiError, ErrorCode};
use super::events::{publish_enrollment_completed, publish_session_changed};
use super::sessions::{
    KioskRealtimeToken, Session, normalize_healthcheck_url, parse_session_config_json,
};
use crate::app::{App, HasDb, HasRealtime};
use crate::db::{self, KioskKeyStore, LocationStore, SessionStore};
use crate::realtime::Handler as _;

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

/// The error for a pending enrollment that is gone or expired.
fn enrollment_gone() -> anyhow::Error {
    anyhow!(
        "Enrollment request not found or expired — make sure the kiosk is still showing its QR code, and that no one \
         else has just set it up"
    )
}

/// What `bindKioskDevice` makes the device: exactly one of a new kiosk or an existing one.
#[derive(OneofObject)]
pub enum KioskBindTarget {
    New(NewKioskInput),
    Existing(ExistingKioskInput),
}

/// A kiosk to create for the device.
#[derive(InputObject)]
pub struct NewKioskInput {
    pub location_id: ID,
    pub name: String,
    /// JSON object of kiosk settings.
    pub config: Option<String>,
    pub healthcheck_url: Option<String>,
}

/// An existing kiosk for the device to become.
#[derive(InputObject)]
pub struct ExistingKioskInput {
    pub id: ID,
    /// The kiosk's `version` when the admin chose it. Refused if it has changed since,
    /// so the admin decides with what is true now (eg that it isn't back online).
    pub expected_version: i64,
}

/// `MutationRoot`'s fields for this module.
pub struct KioskEnrollmentMutation<A> {
    pub(super) app: Arc<A>,
}

impl<A: App + HasDb + HasRealtime + Send + Sync + 'static> KioskEnrollmentMutation<A> {
    /// The `kiosk_key` row of a device asking to be set up: on its QR screen, having
    /// published its key (it re-publishes while it shows the QR code). Only read here:
    /// [`db::SessionStore::bind_session_key`] uses the request up in the same write that binds
    /// the key, conditional on the row's version as read, so of two admins setting up one
    /// device at once only one succeeds.
    async fn requested_kiosk_key(&self, fingerprint: &str) -> Result<db::KioskKey> {
        let now = crate::clock::now_sec();
        self.app
            .db()
            .get_kiosk_key(fingerprint)
            .await?
            .filter(|row| row.is_requested(now) && row.public_key.is_some())
            .ok_or_else(enrollment_gone)
    }

    /// The session `row` is bound to, as read now, if it isn't `keep` and still holds the
    /// key: it gives the key up so the device can become another kiosk.
    ///
    /// Enrollment never dead-ends here: whatever that session is (a stale record from a
    /// kiosk that sat offline past KEY_LIFETIME_S, or a working kiosk being re-enrolled
    /// because it was set up as the wrong kiosk or at the wrong location) it has its key
    /// released so this device can enroll afresh.
    ///
    /// No location check on it, and nothing about it reported back: it may belong to a
    /// location this admin cannot see, and requiring rights there would block the very
    /// case this exists for. Releasing is safe regardless of location — only the device
    /// holding the matching private key ever authenticated as that record, and that
    /// device is the one in front of the admin asking to enroll. The record is left in
    /// place rather than deleted, so its own location's admins can see what became of it.
    async fn key_holder_to_release(
        &self,
        row: &db::KioskKey,
        keep: Option<&str>,
    ) -> Result<Option<db::Session>> {
        let Some(holder_id) = row.session_id.as_deref().filter(|id| Some(*id) != keep) else {
            return Ok(None);
        };
        Ok(self
            .app
            .db()
            .get_session_consistent(holder_id)
            .await?
            .filter(|s| s.key_fingerprint.as_deref() == Some(row.fingerprint.as_str())))
    }

    /// Bind a scanned device's key in one atomic write (see [`db::SessionKeyBind`]), answering a write that lost a
    /// race with what to do about it. The caller tells the kiosk it released to refetch, once the enrolling device
    /// has been told.
    async fn bind_session_key(
        &self,
        row: &db::KioskKey,
        expires_at: u64,
        release: Option<&db::Session>,
        target: db::SessionKeyTarget<'_>,
        enrolling_as: &str,
    ) -> Result<db::SessionKeyBound> {
        let public_key = row.public_key.as_deref().ok_or_else(enrollment_gone)?;
        let bound = self
            .app
            .db()
            .bind_session_key(db::SessionKeyBind {
                now: crate::clock::now_sec(),
                key: db::SessionKeyParams {
                    public_key,
                    fingerprint: &row.fingerprint,
                    expires_at,
                },
                key_version: row.version,
                release,
                target,
            })
            .await
            .map_err(|e| match e {
                db::Error::Conflict(_) => ApiError::new(
                    ErrorCode::Conflict,
                    "Someone else is setting up this kiosk at the same moment — try again",
                )
                .into(),
                e => anyhow::Error::from(e),
            })?
            .map_err(|conflict| match conflict {
                db::SessionKeyBindConflict::Enrollment => enrollment_gone(),
                db::SessionKeyBindConflict::Holder => ApiError::new(
                    ErrorCode::Conflict,
                    "This device was enrolled by someone else while you were setting it up — rescan its QR code and try again",
                )
                .into(),
                db::SessionKeyBindConflict::Target => ApiError::new(
                    ErrorCode::Conflict,
                    "This kiosk was changed or deleted since you opened this page — check it and try again",
                )
                .into(),
            })?;
        if let Some(holder) = release {
            info!(
                "Released key {} from kiosk session {} ({:?}) at location {} so its device could enroll as {}",
                row.fingerprint, holder.id, holder.name, holder.location_id, enrolling_as
            );
        }
        Ok(bound)
    }

    /// Make the device holding `row`'s key a new kiosk. See [`KioskEnrollmentMutation::bind_kiosk_device`].
    async fn bind_as_new_kiosk(
        &self,
        ctx: &Context<'_>,
        row: &db::KioskKey,
        kiosk: NewKioskInput,
    ) -> Result<Session<A>> {
        require_location_write_access(ctx, &kiosk.location_id)?;
        self.app
            .db()
            .get_locations(&[&kiosk.location_id])
            .await?
            .into_iter()
            .next()
            .flatten()
            .ok_or_else(|| anyhow!("Location {:?} not found", kiosk.location_id))?;
        let config = parse_session_config_json(kiosk.config.as_deref())?;
        let healthcheck_url = normalize_healthcheck_url(kiosk.healthcheck_url.as_deref())?;

        let release = self.key_holder_to_release(row, None).await?;
        let bound = self
            .bind_session_key(
                row,
                crate::clock::now_sec() + crate::session_key::KEY_LIFETIME_S,
                release.as_ref(),
                db::SessionKeyTarget::New {
                    location_id: &kiosk.location_id,
                    name: &kiosk.name,
                    config: &config,
                    healthcheck_url: healthcheck_url.as_deref(),
                },
                &format!("{:?} at location {}", kiosk.name, *kiosk.location_id),
            )
            .await?;
        publish_enrollment_completed(
            self.app.as_ref(),
            &row.fingerprint,
            &format!("enrolled:{}", bound.session.id),
        )
        .await;
        // A kiosk re-enrolled from its status dialog is still running as the session it
        // was released from, and listening on that session's channel. Only now, with
        // the new session written, does its refetch resolve the key to it.
        if let Some((session_id, version)) = bound.released {
            publish_session_changed(self.app.as_ref(), &session_id, version).await;
        }
        Ok(Session::new(bound.session))
    }

    /// Make the device holding `row`'s key the existing kiosk `kiosk.id`, which keeps its
    /// name, location, config and history. If the kiosk already holds this key, that is
    /// reactivation: only a short window is granted, which the kiosk's first signed
    /// request widens. See [`KioskEnrollmentMutation::bind_kiosk_device`].
    async fn bind_as_existing_kiosk(
        &self,
        ctx: &Context<'_>,
        row: &db::KioskKey,
        kiosk: ExistingKioskInput,
    ) -> Result<Session<A>> {
        let existing = self
            .app
            .db()
            .get_session_consistent(&kiosk.id)
            .await?
            .ok_or_else(|| anyhow!("Session with ID {:?} missing", kiosk.id))?;
        require_location_write_access(ctx, &existing.location_id)?;
        if !existing.active {
            return Err(anyhow!("This kiosk has been deleted."));
        }
        if i64::try_from(existing.version) != Ok(kiosk.expected_version) {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "This kiosk was changed since you opened this page — check it and try again",
            )
            .into());
        }

        let now = crate::clock::now_sec();
        let reactivating = existing.key_fingerprint.as_deref() == Some(row.fingerprint.as_str());
        let expires_at = if reactivating {
            crate::session_key::reactivated_key_expiry(existing.key_expires_at, now)
        } else {
            now + crate::session_key::KEY_LIFETIME_S
        };
        let release = self.key_holder_to_release(row, Some(&existing.id)).await?;
        let bound = self
            .bind_session_key(
                row,
                expires_at,
                release.as_ref(),
                db::SessionKeyTarget::Existing(&existing),
                &format!("{:?} at location {}", existing.name, existing.location_id),
            )
            .await?;
        if reactivating {
            info!(
                "Reactivated kiosk session {} at location {} until {}",
                existing.id, existing.location_id, expires_at
            );
        } else {
            info!(
                "Kiosk session {} at location {} replaced its device with key {}",
                existing.id, existing.location_id, row.fingerprint
            );
        }
        publish_enrollment_completed(
            self.app.as_ref(),
            &row.fingerprint,
            &format!("bound:{}:{}", existing.id, bound.session.version),
        )
        .await;
        // The released kiosk, and (unless this is the device it was already on) the old
        // device still running as this kiosk, refetch and find their key gone.
        let changed = bound
            .released
            .into_iter()
            .chain((!reactivating).then(|| (bound.session.id.clone(), bound.session.version)));
        for (session_id, version) in changed {
            publish_session_changed(self.app.as_ref(), &session_id, version).await;
        }
        Ok(Session::new(bound.session))
    }
}

#[Object]
impl<A: App + HasDb + HasRealtime + Send + Sync + 'static> KioskEnrollmentMutation<A> {
    /// Publish a kiosk's public key as a request to be set up (public-key/QR flow),
    /// recorded in the key's `kiosk_key` row. The kiosk re-submits every ~10 min while
    /// on its QR screen; an admin then scans the kiosk's QR code and binds the device
    /// with [`bind_kiosk_device`]. Returns the server-computed key fingerprint (hex
    /// SHA-256 of the SPKI DER) that the QR code carries.
    ///
    /// Intentionally unauthenticated and cheap to serve: the input is strictly validated
    /// (must be a well-formed P-256 SPKI ≤200 bytes) and writes are keyed by fingerprint,
    /// so a flood from one key only ever touches one item. A short-lived record already
    /// present is not rewritten (write-suppression below).
    async fn submit_enrollment_key(&self, public_key: String) -> Result<String> {
        let (_, fingerprint) = crate::session_key::validate_public_key_spki_b64(&public_key)
            .map_err(|e| anyhow!("Invalid public key: {e:#}"))?;
        let now = crate::clock::now_sec();

        // Write-suppression: if a fresh request is already recorded (written in roughly
        // the last 10 min, i.e. >20 min left of its 30), skip the write. The kiosk
        // polls every ~10 min, so steady state is about one write per 20 min per kiosk.
        let fresh_threshold = now + crate::session_key::PENDING_ENROLLMENT_TTL_S - 10 * 60;
        if self
            .app
            .db()
            .get_kiosk_key(&fingerprint)
            .await?
            .and_then(|row| row.request_expires_at)
            .is_some_and(|t| t > fresh_threshold)
        {
            return Ok(fingerprint);
        }

        let expires_at = now + crate::session_key::PENDING_ENROLLMENT_TTL_S;
        self.app
            .db()
            .record_kiosk_key_request(&fingerprint, &public_key, now, expires_at)
            .await?;
        Ok(fingerprint)
    }

    /// Set up the device on a kiosk's QR screen (identified by its key fingerprint, from
    /// the QR code) as a new kiosk or an existing one. This is the one way a device is
    /// bound to a kiosk (plans/kiosk-key-binding.md): it covers enrolling a new kiosk,
    /// moving an existing kiosk to a computer that lost its key, and reactivating a kiosk
    /// that expired, which is binding it to the device it is already on.
    ///
    /// Refused unless the device is still asking and its key is still at
    /// `expectedKeyVersion`, the `version` the admin's page read from
    /// `pendingEnrollmentKey`: so a page left open after someone else set the device up
    /// can't move it again. Any other kiosk holding the key gives it up, wherever it is.
    /// It stays listed at its own location so the admins there can see what became of
    /// it, and nothing about it is reported back to the caller, who may have no access
    /// to that location.
    #[graphql(guard = "AuthGuard::new(AuthRequirement::User)")]
    async fn bind_kiosk_device(
        &self,
        ctx: &Context<'_>,
        key_fingerprint: String,
        #[graphql(desc = "The `version` from `pendingEnrollmentKey` when the page loaded.")]
        expected_key_version: i64,
        target: KioskBindTarget,
    ) -> Result<Session<A>> {
        require_writable(ctx)?;
        require_not_oauth_grant(ctx, "Setting up a kiosk")?;
        let row = self.requested_kiosk_key(&key_fingerprint).await?;
        if i64::try_from(row.version) != Ok(expected_key_version) {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "This computer was set up by someone else since you opened this page — check it and try again",
            )
            .into());
        }
        match target {
            KioskBindTarget::New(kiosk) => self.bind_as_new_kiosk(ctx, &row, kiosk).await,
            KioskBindTarget::Existing(kiosk) => self.bind_as_existing_kiosk(ctx, &row, kiosk).await,
        }
    }
}

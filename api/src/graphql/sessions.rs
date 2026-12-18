//! Kiosks, which the schema calls sessions, and their realtime tokens.

use super::LocationId;
use super::auth::{AuthGuard, AuthRequirement, require_location_access};
use super::dataloader::DatabaseLoader;
use super::locations::Location;
use crate::app::App;
use crate::app::HasDb;
use crate::app::HasRealtime;
use crate::auth::AuthInfo;
use crate::db;
use crate::db::SessionStore;
use crate::realtime;
use crate::realtime::Handler as _;
use anyhow::Result;
use anyhow::anyhow;
use async_graphql::Context;
use async_graphql::ID;
use async_graphql::Json;
use async_graphql::Object;
use async_graphql::SimpleObject;
use async_graphql::dataloader::DataLoader;
use std::marker::PhantomData;
use std::sync::Arc;

/// An Ably `TokenRequest`, signed server-side, that a kiosk can hand straight
/// to ably-js's `authCallback` to authenticate for its own channel — see
/// `kioskRealtimeToken` and `enrollmentRealtimeToken`. Field names and shapes mirror Ably's own wire format
/// (<https://ably.com/docs/api/rest-api#token-request-spec>) so no translation
/// is needed on the client.
///
/// `timestamp` is a `Float`, not an `Int`: GraphQL's `Int` is 32-bit, and a
/// Unix-epoch-*milliseconds* timestamp doesn't fit. `ttl` (a fixed one hour in
/// milliseconds) does fit comfortably and stays an `Int`.
#[derive(SimpleObject, Clone, Debug)]
pub struct AblyTokenRequest {
    pub key_name: String,
    pub ttl: i64,
    pub capability: String,
    pub client_id: String,
    pub timestamp: f64,
    pub nonce: String,
    pub mac: String,
}

impl From<realtime::TokenRequest> for AblyTokenRequest {
    fn from(t: realtime::TokenRequest) -> Self {
        Self {
            key_name: t.key_name,
            ttl: t.ttl,
            capability: t.capability,
            client_id: t.client_id,
            timestamp: t.timestamp as f64,
            nonce: t.nonce,
            mac: t.mac,
        }
    }
}

/// A signed realtime token together with the exact channel it authorizes.
#[derive(SimpleObject, Clone, Debug)]
pub struct KioskRealtimeToken {
    /// The Ably channel this token authorizes: a location's period open/close
    /// events for `kioskRealtimeToken`, or a pending key's enrollment-completed
    /// signal for `enrollmentRealtimeToken`. Pass straight to `ably-js`'s
    /// `channels.get(channel)`.
    pub channel: String,
    /// The kiosk's own session channel, which the token also covers: it carries
    /// `session.updated` (an admin edit, with the new name and config) and
    /// `session.changed` (refetch the session). Null for `enrollmentRealtimeToken`.
    pub session_channel: Option<String>,
    pub token_request: AblyTokenRequest,
}

/// A kiosk whose `last_contact` is newer than this counts as online. A kiosk with
/// realtime session pushes polls (and so refreshes `last_contact`) every 15 min
/// ±10%, so this leaves room for one slow or splayed poll.
pub(super) const ONLINE_SESSION_SECONDS: u64 = 20 * 60;

/// A kiosk's self-report, as last written by [`crate::auth::touch_session`].
///
/// Every field is nullable: a client only reports what it can observe, and the fields it
/// leaves out are cleared rather than kept, so a null here means "not reported as of
/// `updatedAt`" and never "reported once, long ago".
pub struct SessionClientInfo {
    info: crate::client_info::ClientInfo,
    updated_at: Option<u64>,
}

#[Object]
impl SessionClientInfo {
    /// Build channel the client was deployed from: `prod`, `preprod`, `qa`, `test` or
    /// `dev`. Worth watching: `preprod` and `qa` builds run against the production
    /// database, so a kiosk reporting either is on live data from a non-prod front-end.
    async fn env(&self) -> Option<&str> {
        self.info.env.as_deref()
    }

    /// The origin the client was actually loaded from, e.g. `https://new.seslogin.com`.
    /// Unlike `env` this can't be stale or misconfigured at build time.
    async fn origin(&self) -> Option<&str> {
        self.info.origin.as_deref()
    }

    /// The GraphQL endpoint the client believes it is talking to. A mismatch against
    /// `origin` means a front-end pointed at another environment's API.
    async fn api_url(&self) -> Option<&str> {
        self.info.api_url.as_deref()
    }

    /// Kiosk profile from the `/kiosk/:profile` route — which stored identity a shared
    /// device is running under.
    async fn profile(&self) -> Option<&str> {
        self.info.profile.as_deref()
    }

    /// Browser and OS, taken from the request's `User-Agent` rather than self-reported.
    async fn user_agent(&self) -> Option<&str> {
        self.info.user_agent.as_deref()
    }

    /// Viewport as `<width>x<height>@<devicePixelRatio>`.
    async fn screen(&self) -> Option<&str> {
        self.info.screen.as_deref()
    }

    /// `standalone`, `fullscreen`, `minimal-ui` or `browser` — whether the kiosk is
    /// installed as intended or running in a normal browser tab.
    async fn display_mode(&self) -> Option<&str> {
        self.info.display_mode.as_deref()
    }

    /// IANA zone name the client's browser is set to.
    async fn timezone(&self) -> Option<&str> {
        self.info.timezone.as_deref()
    }

    /// Client clock minus server clock, in seconds; negative means the client is behind.
    /// A large value predicts signed-key auth failures, whose timestamp window this
    /// breaks before anything else does.
    async fn clock_skew_secs(&self) -> Option<i64> {
        self.info.clock_skew_secs
    }

    /// Seconds since the client page loaded. A kiosk whose uptime keeps resetting is
    /// reloading or crash-looping.
    async fn uptime_secs(&self) -> Option<i64> {
        self.info.uptime_secs.map(|s| s as i64)
    }

    /// A newer build the client has seen but not yet reloaded into — the reason a
    /// `clientVersion` can look stale on a perfectly healthy kiosk.
    async fn pending_version(&self) -> Option<&str> {
        self.info.pending_version.as_deref()
    }

    /// Failed server contacts since the page loaded.
    async fn contact_failures(&self) -> Option<i64> {
        self.info.contact_failures.map(|c| c as i64)
    }

    /// When this snapshot was written, in Unix seconds.
    async fn updated_at(&self) -> Option<i64> {
        self.updated_at.map(|ts| ts as i64)
    }
}

#[derive(Debug, PartialEq)]
pub struct Session<A: App + HasDb + Send + Sync> {
    _marker: std::marker::PhantomData<A>,
    pub(super) rec: db::Session,
}

impl<A: App + HasDb + Send + Sync> Session<A> {
    pub(crate) fn new(rec: db::Session) -> Self {
        Self {
            _marker: Default::default(),
            rec,
        }
    }
}

impl<A: App + HasDb + Send + Sync> Clone for Session<A> {
    fn clone(&self) -> Self {
        Self {
            _marker: Default::default(),
            rec: self.rec.clone(),
        }
    }
}

#[Object]
impl<A: App + HasDb + Send + Sync + 'static> Session<A> {
    async fn id(&self) -> ID {
        ID(self.rec.id.clone())
    }

    async fn last_contact(&self) -> Option<i64> {
        self.rec.last_contact.map(|ts| ts as i64)
    }

    /// Increases whenever an admin changes this session or its key is released or it
    /// is deleted — not on heartbeats. Lets a kiosk tell a stale realtime message or
    /// refetch from a fresh one.
    async fn version(&self) -> i64 {
        self.rec.version as i64
    }

    async fn client_version(&self) -> Option<&str> {
        self.rec.client_version.as_deref()
    }

    /// What this kiosk last reported about itself. Null for one that has never reported —
    /// an old client, or a kiosk that has not authenticated since this was deployed.
    async fn client_info(&self) -> Option<SessionClientInfo> {
        self.rec.client_info.as_ref().map(|info| SessionClientInfo {
            info: info.clone(),
            updated_at: self.rec.client_info_updated_at,
        })
    }

    /// When this kiosk's enrolled key stops authenticating. Null once its key was released.
    async fn key_expires_at(&self) -> Option<i64> {
        self.rec.key_expires_at.map(|ts| ts as i64)
    }

    async fn name(&self) -> &String {
        &self.rec.name
    }

    async fn location_id(&self) -> ID {
        ID(self.rec.location_id.clone())
    }

    async fn location(&self, ctx: &Context<'_>) -> Result<Location<A>> {
        let loader = ctx.data_unchecked::<DataLoader<DatabaseLoader<A>>>();
        loader
            .load_one(LocationId(ID(self.rec.location_id.clone())))
            .await
            .map_err(|e| anyhow!("Failed to load location via DataLoader: {}", e))?
            .flatten()
            .ok_or_else(|| anyhow!("Location with ID {} missing", self.rec.location_id))
    }

    async fn healthcheck_url(&self) -> Option<&str> {
        self.rec.healthcheck_url.as_deref()
    }

    async fn config(&self) -> Json<serde_json::Map<String, serde_json::Value>> {
        Json(self.rec.config.clone())
    }

    /// Whether this kiosk holds an enrolled key. False only for a leftover whose key was
    /// released (see `keyReleasedAt`), and for a kiosk once set up with the removed
    /// 6-digit code that was never converted — neither can authenticate.
    async fn key_enrolled(&self) -> bool {
        self.rec.key_fingerprint.is_some()
    }

    /// When this kiosk's key was released because its device was set up again by scanning
    /// its QR code, which moved the key onto a new kiosk entry. Non-null only for such a
    /// leftover: it no longer authenticates, can never come back online, and is safe to
    /// delete. Null for every working kiosk.
    async fn key_released_at(&self) -> Option<i64> {
        self.rec.key_released_at.map(|t| t as i64)
    }

    /// Hex SHA-256 of the kiosk's enrolled public key (SPKI DER), or null once its key
    /// was released. The kiosk shows the same value under its enrollment QR
    /// code, so an admin can check they are reactivating the device in front of them.
    async fn key_fingerprint(&self) -> Option<&str> {
        self.rec.key_fingerprint.as_deref()
    }

    /// Whether scanning the kiosk's QR code would bring it back right now: a QR-enrolled
    /// kiosk that has expired *and* is currently switched on showing its QR screen, so
    /// `bindKioskDevice` with it as the existing target would reactivate it.
    async fn reactivatable(&self, ctx: &Context<'_>) -> Result<bool> {
        let now = crate::clock::now_sec();
        // Cheap checks first: only a lapsed key-enrolled kiosk costs a DB read.
        let Some(fingerprint) = self.rec.key_fingerprint.as_deref() else {
            return Ok(false);
        };
        if !self.rec.active || !crate::session_key::key_expired(self.rec.key_expires_at, now) {
            return Ok(false);
        }

        let app = ctx.data_unchecked::<Arc<A>>();
        Ok(
            crate::session_key::pending_request_expiry(app.db(), fingerprint, now)
                .await?
                .is_some(),
        )
    }

    async fn created_at(&self) -> Option<i64> {
        self.rec.created_at.map(|t| t as i64)
    }

    async fn updated_at(&self) -> Option<i64> {
        self.rec.updated_at.map(|t| t as i64)
    }
}

/// `QueryRoot`'s fields for this module.
pub struct SessionsQuery<A>(pub(super) PhantomData<A>);

#[Object]
impl<A: App + HasDb + HasRealtime + Send + Sync + 'static> SessionsQuery<A> {
    #[graphql(guard = "AuthGuard::new(AuthRequirement::Authenticated)")]
    async fn session(
        &self,
        ctx: &Context<'_>,
        #[graphql(desc = "ID for the session to look up")] id: Option<ID>,
    ) -> Result<Session<A>> {
        let auth = ctx.data_opt::<AuthInfo>();
        let session_id = match id {
            Some(id) => id.to_string(),
            None => match auth {
                Some(AuthInfo::Session { id, .. }) => id.to_string(),
                Some(AuthInfo::User { .. })
                | Some(AuthInfo::ApiToken { .. })
                | Some(AuthInfo::PeriodLink { .. })
                | Some(AuthInfo::Member { .. }) => {
                    return Err(anyhow!("Cannot query without session ID"));
                }
                None => {
                    return Err(anyhow!("Cannot query without session ID if not logged in"));
                }
            },
        };

        if session_id.is_empty() {
            return Err(anyhow!("Session ID cannot be empty"));
        }
        let app = ctx.data_unchecked::<Arc<A>>().clone();
        let rec = app
            .db()
            .get_sessions(&[&session_id])
            .await?
            .into_iter()
            .next()
            .flatten()
            .ok_or_else(|| anyhow!("Session with ID {:?} missing", session_id))?;
        require_location_access(ctx, &rec.location_id)?;
        Ok(Session::new(rec))
    }

    /// A signed Ably token request scoped to exactly this kiosk's own
    /// location channel (`kiosk:<db_prefix>:<location_id>`, subscribe-only).
    /// The location comes from the caller's own session record, never from an
    /// argument, and the capability is covered by the MAC, so a kiosk cannot
    /// widen it to another location's channel. Hand
    /// `tokenRequest` straight to ably-js's `authCallback`.
    ///
    /// `None` means realtime publishing is disabled server-side (no
    /// `ABLY_API_KEY` configured); the kiosk should fall back to polling.
    #[graphql(guard = "AuthGuard::new(AuthRequirement::Session)")]
    async fn kiosk_realtime_token(&self, ctx: &Context<'_>) -> Result<Option<KioskRealtimeToken>> {
        let (session_id, location_id) = match ctx.data_opt::<AuthInfo>() {
            Some(AuthInfo::Session { id, location }) => (id.clone(), location.clone()),
            _ => {
                return Err(anyhow!(
                    "Cannot request a realtime token without session auth"
                ));
            }
        };
        let app = ctx.data_unchecked::<Arc<A>>();
        let token = app
            .realtime()
            .kiosk_token_request(&location_id, &session_id)
            .await?;
        Ok(token.map(|t| KioskRealtimeToken {
            channel: t.channel,
            session_channel: t.session_channel,
            token_request: t.token_request.into(),
        }))
    }
}

//! Kiosks, which the schema calls sessions, and their realtime tokens.

use anyhow::{Result, anyhow};
use async_graphql::dataloader::DataLoader;
use async_graphql::{Context, ID, Json, Object, SimpleObject};
use std::marker::PhantomData;
use std::sync::Arc;

use super::LocationId;
use super::auth::{
    AuthGuard, AuthRequirement, require_location_access, require_location_write_access,
    require_writable,
};
use super::dataloader::DatabaseLoader;
use super::events::{publish_session_changed, publish_session_updated};
use super::locations::Location;
use crate::app::{App, HasDb, HasRealtime};
use crate::auth::AuthInfo;
use crate::db::{self, SessionStore, UserStore};
use crate::offline_alert;
use crate::realtime::{self, Handler as _};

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

/// Check the caller is a signed-in user (not a kiosk, API token or edit link) who is an
/// Admin at `location_id`, or a super user. Offline alert settings name other users and
/// show their email addresses, so they are only for the people who manage the unit:
/// [`require_location_write_access`] alone would also admit the unit's own kiosks.
pub(super) fn require_unit_admin_user(ctx: &Context<'_>, location_id: &str) -> Result<()> {
    match ctx.data_opt::<AuthInfo>() {
        Some(AuthInfo::User { .. }) => require_location_write_access(ctx, location_id),
        _ => Err(super::error::ApiError::forbidden(
            "Only a unit's Admins can see who is emailed about its kiosks",
        )
        .into()),
    }
}

/// Someone a kiosk's offline alerts go to.
#[derive(SimpleObject, Clone, Debug)]
pub struct OfflineAlertRecipient {
    pub user_id: ID,
    /// Null if the user no longer exists.
    pub email: Option<String>,
    /// Whether they would be emailed now: enabled, with an Admin or Read only role at
    /// the kiosk's unit. One who no longer qualifies stays listed, so an Admin can see
    /// why they get nothing and remove them, but is skipped when an alert goes out.
    pub qualifies: bool,
}

/// A kiosk's offline alert settings: who is emailed when it stops checking in, and
/// after how long.
pub struct SessionOfflineAlert {
    session: db::Session,
    recipients: Vec<OfflineAlertRecipient>,
}

#[Object]
impl SessionOfflineAlert {
    /// Off by default: some kiosks are switched off between uses.
    async fn enabled(&self) -> bool {
        self.session.offline_alert.enabled
    }

    /// The threshold an Admin chose, in seconds, or null for the default.
    async fn after_seconds(&self) -> Option<i64> {
        self.session.offline_alert.after_secs.map(|s| s as i64)
    }

    /// How long since its last contact before this kiosk counts as offline, as alerts
    /// apply it now: the chosen threshold, or the default, raised to the minimum for
    /// the environment the kiosk last said it runs on.
    async fn effective_after_seconds(&self) -> i64 {
        offline_alert::effective_after_secs(&self.session) as i64
    }

    /// The thresholds this kiosk may be given, in seconds, shortest (the default)
    /// first. Shorter on preprod, from the kiosk's own last report.
    async fn threshold_options(&self) -> Vec<i64> {
        offline_alert::thresholds(&self.session)
            .iter()
            .map(|&s| s as i64)
            .collect()
    }

    /// Who is emailed, ordered by user id.
    async fn recipients(&self) -> &[OfflineAlertRecipient] {
        &self.recipients
    }
}

impl SessionOfflineAlert {
    async fn load<A: App + HasDb>(app: &A, session: db::Session) -> Result<Self> {
        let ids = &session.offline_alert.user_ids;
        let users = if ids.is_empty() {
            vec![]
        } else {
            app.db().get_users(ids).await?
        };
        let recipients = ids
            .iter()
            .zip(users)
            .map(|(id, user)| OfflineAlertRecipient {
                user_id: ID(id.clone()),
                qualifies: user
                    .as_ref()
                    .is_some_and(|u| offline_alert::user_qualifies(u, &session.location_id)),
                email: user.map(|u| u.email),
            })
            .collect();
        Ok(Self {
            session,
            recipients,
        })
    }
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

    /// Who is emailed when this kiosk goes offline, and after how long. Null unless the
    /// caller is a user who is an Admin at the kiosk's unit (or a super user): it names
    /// other users, so neither the kiosk itself nor Read only users see it.
    async fn offline_alert(&self, ctx: &Context<'_>) -> Result<Option<SessionOfflineAlert>> {
        if require_unit_admin_user(ctx, &self.rec.location_id).is_err() {
            return Ok(None);
        }
        let app = ctx.data_unchecked::<Arc<A>>();
        Ok(Some(
            SessionOfflineAlert::load(app.as_ref(), self.rec.clone()).await?,
        ))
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

pub(super) fn parse_session_config_json(
    config: Option<&str>,
) -> Result<serde_json::Map<String, serde_json::Value>> {
    let Some(config) = config else {
        return Ok(serde_json::Map::new());
    };
    if config.trim().is_empty() {
        return Ok(serde_json::Map::new());
    }

    match serde_json::from_str::<serde_json::Value>(config)? {
        serde_json::Value::Object(obj) => Ok(obj),
        _ => Err(anyhow!("Session config must be a JSON object")),
    }
}

pub(super) fn normalize_healthcheck_url(healthcheck_url: Option<&str>) -> Result<Option<String>> {
    let Some(healthcheck_url) = healthcheck_url.map(str::trim) else {
        return Ok(None);
    };

    if healthcheck_url.is_empty() {
        return Ok(None);
    }

    if healthcheck_url.len() > 255 {
        return Err(anyhow!("Health check URL must be 255 characters or fewer"));
    }

    let parsed = reqwest::Url::parse(healthcheck_url)
        .map_err(|_| anyhow!("Health check URL must be a valid absolute URL"))?;

    match parsed.scheme() {
        "http" | "https" => Ok(Some(healthcheck_url.to_string())),
        _ => Err(anyhow!("Health check URL must use http or https")),
    }
}

/// `MutationRoot`'s fields for this module.
pub struct SessionsMutation<A> {
    pub(super) app: Arc<A>,
}

#[Object]
impl<A: App + HasDb + HasRealtime + Send + Sync + 'static> SessionsMutation<A> {
    #[graphql(guard = "AuthGuard::new(AuthRequirement::User)")]
    async fn update_session(
        &self,
        ctx: &Context<'_>,
        id: ID,
        name: String,
        config: Option<String>,
        healthcheck_url: Option<String>,
    ) -> Result<Session<A>> {
        require_writable(ctx)?;
        let existing = self
            .app
            .db()
            .get_sessions(&[&id])
            .await?
            .into_iter()
            .next()
            .flatten()
            .ok_or_else(|| anyhow!("Session with ID {:?} missing", id))?;
        require_location_write_access(ctx, &existing.location_id)?;

        let config = parse_session_config_json(config.as_deref())?;
        let healthcheck_url = normalize_healthcheck_url(healthcheck_url.as_deref())?;
        let version = self
            .app
            .db()
            .update_session(
                &id,
                db::SessionUpdateShape::Fields {
                    name: &name,
                    config: &config,
                    healthcheck_url: healthcheck_url.as_deref(),
                },
            )
            .await?;
        if let Some(version) = version {
            publish_session_updated(self.app.as_ref(), &id, version, &name, &config).await;
        }

        let rec = self.app.db().get_sessions(&[&id]).await?;
        Ok(Session::new(rec.into_iter().next().flatten().ok_or_else(
            || anyhow!("Session with ID {:?} missing", id),
        )?))
    }

    /// Set who is emailed when this kiosk goes offline, and after how long. Admins of
    /// the kiosk's unit only. `afterSeconds` must be one of the kiosk's
    /// `offlineAlert.thresholdOptions`, or null for the default. Each of `userIds` must
    /// be an enabled user with an Admin or Read only role at the unit, except people
    /// already chosen, who are kept (and skipped when an alert goes out) until removed.
    #[graphql(guard = "AuthGuard::new(AuthRequirement::User)")]
    async fn update_session_offline_alert(
        &self,
        ctx: &Context<'_>,
        id: ID,
        enabled: bool,
        after_seconds: Option<i64>,
        user_ids: Vec<ID>,
    ) -> Result<Session<A>> {
        require_writable(ctx)?;
        let existing = self
            .app
            .db()
            .get_session_consistent(&id)
            .await?
            .ok_or_else(|| anyhow!("Session with ID {:?} missing", id))?;
        require_unit_admin_user(ctx, &existing.location_id)?;
        if !existing.is_live() {
            return Err(anyhow!("This kiosk is no longer in use"));
        }

        let after_secs = match after_seconds {
            None => None,
            Some(secs) => {
                let options = offline_alert::thresholds(&existing);
                match u64::try_from(secs).ok().filter(|s| options.contains(s)) {
                    Some(secs) => Some(secs),
                    None => {
                        let named: Vec<String> = options
                            .iter()
                            .map(|&s| offline_alert::describe_secs(s))
                            .collect();
                        return Err(anyhow!(
                            "Offline for must be one of {} for this kiosk",
                            named.join(", ")
                        ));
                    }
                }
            }
        };

        let mut user_ids: Vec<String> = user_ids.into_iter().map(|id| id.0).collect();
        user_ids.sort();
        user_ids.dedup();
        if user_ids.len() > offline_alert::MAX_RECIPIENTS {
            return Err(anyhow!(
                "Choose at most {} people to email",
                offline_alert::MAX_RECIPIENTS
            ));
        }
        if enabled && user_ids.is_empty() {
            return Err(anyhow!("Choose at least one person to email"));
        }
        let new_ids: Vec<&String> = user_ids
            .iter()
            .filter(|id| !existing.offline_alert.user_ids.contains(id))
            .collect();
        if !new_ids.is_empty() {
            let users = self.app.db().get_users(&new_ids).await?;
            if new_ids.iter().zip(&users).any(|(_, user)| {
                !user
                    .as_ref()
                    .is_some_and(|u| offline_alert::user_qualifies(u, &existing.location_id))
            }) {
                return Err(anyhow!(
                    "Only enabled users with access to this unit can be emailed about its kiosks"
                ));
            }
        }

        self.app
            .db()
            .update_session(
                &id,
                db::SessionUpdateShape::OfflineAlert {
                    enabled,
                    after_secs,
                    user_ids: &user_ids,
                },
            )
            .await?;
        let rec = self
            .app
            .db()
            .get_session_consistent(&id)
            .await?
            .ok_or_else(|| anyhow!("Session with ID {:?} missing", id))?;
        Ok(Session::new(rec))
    }

    #[graphql(guard = "AuthGuard::new(AuthRequirement::User)")]
    async fn delete_session(&self, ctx: &Context<'_>, id: ID) -> Result<bool> {
        require_writable(ctx)?;
        let existing = self
            .app
            .db()
            .get_sessions(&[&id])
            .await?
            .into_iter()
            .next()
            .flatten()
            .ok_or_else(|| anyhow!("Session with ID {:?} missing", id))?;
        require_location_write_access(ctx, &existing.location_id)?;

        let version = self
            .app
            .db()
            .update_session(&id, db::SessionUpdateShape::Delete)
            .await?;
        // Its kiosk's refetch now 401s, which takes it to the enrollment screen.
        if let Some(version) = version {
            publish_session_changed(self.app.as_ref(), &id, version).await;
        }
        Ok(true)
    }
}

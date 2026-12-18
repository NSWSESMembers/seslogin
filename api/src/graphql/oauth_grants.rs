//! OAuth: the consent page's request and the "Connected apps" list.

#![allow(clippy::too_many_arguments)]

use anyhow::{Context as _, Result, anyhow};
use async_graphql::{Context, ID, Object, SimpleObject};
use std::marker::PhantomData;
use std::sync::Arc;

use super::auth::{AuthGuard, AuthRequirement, require_not_oauth_grant, require_writable};
use crate::app::{App, HasDb};
use crate::auth::{self, AuthInfo};
use crate::db::{self, EphemeralStateStore, OAuthGrantStore};
use crate::oauth;

/// What the OAuth consent screen needs to show before a user approves or denies
/// an authorization request: the client's name, and — the one value that
/// actually matters for a dynamically registered client, whose name is
/// self-claimed — the host it will redirect back to.
#[derive(SimpleObject, Clone, Debug)]
pub struct OAuthAuthorizationRequest {
    pub client_name: String,
    /// Host of the redirect URI. Meaningless for a first-party app's custom
    /// scheme (`tally://oauth/callback` gives `oauth`), so show
    /// `isFirstParty` instead when it's true.
    pub redirect_host: String,
    /// One of SESLogin's own apps (`oauth_clients::STATIC_CLIENTS`), whose name
    /// and redirect are fixed in code, rather than a self-registered client.
    pub is_first_party: bool,
    /// A development build of a first-party app, redirecting to the Expo server
    /// on a developer's machine (`redirectHost`, with its port). Only a developer
    /// account gets this far; anyone else is refused.
    pub is_development_build: bool,
}

/// A user's "connected app" — an authorized OAuth client. Never exposes the
/// token hashes or the (self-claimed, DCR-issued) `client_id`; the redirect
/// host is what actually identifies the client to a viewer, same reasoning as
/// `OAuthAuthorizationRequest` on the consent screen.
#[derive(Debug, Clone, PartialEq)]
pub struct OAuthGrant {
    rec: db::OAuthGrant,
}

impl OAuthGrant {
    pub(crate) fn new(rec: db::OAuthGrant) -> Self {
        Self { rec }
    }
}

#[Object]
impl OAuthGrant {
    async fn id(&self) -> ID {
        ID(self.rec.id.clone())
    }
    async fn client_name(&self) -> &str {
        &self.rec.client_name
    }
    /// Host the client's tokens redirect back to. Shown instead of the
    /// (unauthenticated, self-claimed) client name alone, same as on the
    /// consent screen. Meaningless when `isFirstParty`, so show that instead.
    async fn redirect_host(&self) -> String {
        url::Url::parse(&self.rec.redirect_uri)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
            .unwrap_or_else(|| self.rec.redirect_uri.clone())
    }
    /// Granted to one of SESLogin's own apps (`oauth_clients::STATIC_CLIENTS`)
    /// at one of its registered redirects. False for a self-registered client,
    /// and for a development build's grant, which shows its address instead.
    async fn is_first_party(&self) -> bool {
        crate::oauth_clients::static_client(&self.rec.client_id)
            .is_some_and(|c| c.redirect_uris.contains(&self.rec.redirect_uri.as_str()))
    }
    async fn scope(&self) -> &str {
        &self.rec.scope
    }
    async fn created_at(&self) -> i64 {
        self.rec.created_at as i64
    }
    async fn last_used_at(&self) -> Option<i64> {
        self.rec.last_used_at.map(|t| t as i64)
    }
    /// When this grant's refresh token stops working if it's never used
    /// again. Sliding: it moves out on every refresh, up to `expires_at`
    /// (the grant's absolute cap, not exposed here since it isn't a useful
    /// signal to show — a grant in active use never approaches it).
    async fn refresh_expires_at(&self) -> i64 {
        self.rec.refresh_expires_at as i64
    }
}

/// `QueryRoot`'s fields for this module.
pub struct OAuthGrantsQuery<A>(pub(super) PhantomData<A>);

#[Object]
impl<A: App + HasDb + Send + Sync + 'static> OAuthGrantsQuery<A> {
    /// Look up an OAuth client + redirect URI before showing the consent
    /// screen. Deliberately returns nothing about the client beyond its
    /// (self-claimed, DCR is unauthenticated) name and the redirect host — the
    /// consent page shows the host prominently precisely because the name alone
    /// can't be trusted.
    #[graphql(guard = "AuthGuard::new(AuthRequirement::User)")]
    async fn oauth_authorization_request(
        &self,
        ctx: &Context<'_>,
        client_id: String,
        redirect_uri: String,
    ) -> Result<OAuthAuthorizationRequest> {
        let app = ctx.data_unchecked::<Arc<A>>();
        let client = crate::oauth_clients::resolve_client(
            &app.server_secret().oauth_client_id_key(),
            &client_id,
        )
        .ok_or_else(|| anyhow!("Unknown or invalid client"))?;
        if client.member_sign_in {
            return Err(super::tally_sign_in::member_sign_in_client(&client));
        }
        let is_development_build =
            super::auth::check_oauth_redirect(ctx, &**app, &client, &redirect_uri).await?;
        let url = url::Url::parse(&redirect_uri)
            .map_err(|_| anyhow!("redirect_uri is not a valid URL"))?;
        let host = url
            .host_str()
            .ok_or_else(|| anyhow!("redirect_uri has no host"))?;
        // A development build is identified by the machine serving it, port and all.
        let redirect_host = match url.port() {
            Some(port) if is_development_build => format!("{host}:{port}"),
            _ => host.to_string(),
        };
        Ok(OAuthAuthorizationRequest {
            is_first_party: client.is_first_party(),
            is_development_build,
            client_name: client.client_name,
            redirect_host,
        })
    }
}

/// `MutationRoot`'s fields for this module.
pub struct OAuthGrantsMutation<A> {
    pub(super) app: Arc<A>,
}

#[Object]
impl<A: App + HasDb + Send + Sync + 'static> OAuthGrantsMutation<A> {
    /// Approve an OAuth authorization request: the user has seen the consent
    /// screen (`oauthAuthorizationRequest`) and clicked "Approve". Mints a
    /// single-use authorization code and returns the client's `redirect_uri`
    /// with `code` (and `state`, if given) appended — the caller just navigates
    /// there.
    ///
    /// Re-validates the client id and redirect URI itself rather than trusting
    /// whatever the consent page last read: nothing stops a client from calling
    /// this directly, so every check the query made is repeated here.
    #[graphql(guard = "AuthGuard::new(AuthRequirement::User)")]
    async fn approve_oauth_authorization(
        &self,
        ctx: &Context<'_>,
        client_id: String,
        redirect_uri: String,
        code_challenge: String,
        code_challenge_method: String,
        scope: Option<String>,
        resource: Option<String>,
        state: Option<String>,
    ) -> Result<String> {
        require_writable(ctx)?;
        require_not_oauth_grant(ctx, "Connecting an app")?;
        let user_id = match ctx.data_opt::<AuthInfo>() {
            Some(AuthInfo::User { id, .. }) => id.clone(),
            _ => return Err(anyhow!("Must provide user token")),
        };

        let client = crate::oauth_clients::resolve_client(
            &self.app.server_secret().oauth_client_id_key(),
            &client_id,
        )
        .ok_or_else(|| anyhow!("Unknown or invalid client"))?;
        if client.member_sign_in {
            return Err(super::tally_sign_in::member_sign_in_client(&client));
        }
        super::auth::check_oauth_redirect(ctx, &*self.app, &client, &redirect_uri).await?;
        // Path only: there's no reliable API base URL here. The token endpoint
        // checks the full URL; this just refuses early, before a code is minted.
        if let Some(resource) = &resource
            && !client.allows_resource_path(resource)
        {
            return Err(anyhow!("resource is not available to this client"));
        }
        if code_challenge_method != "S256" {
            return Err(anyhow!("code_challenge_method must be S256"));
        }
        // RFC 7636 S256 challenges are exactly the base64url (no padding)
        // encoding of a 32-byte SHA-256 digest: always 43 characters.
        if code_challenge.len() != 43
            || !code_challenge
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err(anyhow!(
                "code_challenge does not look like a valid S256 challenge"
            ));
        }
        if let Some(scope) = &scope
            && scope != oauth::DEFAULT_SCOPE
        {
            return Err(anyhow!("Unsupported scope: {scope:?}"));
        }

        let now = crate::clock::now_sec();
        let code = crate::nonce::generate_nonce(32);
        let payload = crate::oauth_http::AuthCodePayload {
            user_id: Some(user_id),
            person_id: None,
            client_id: client_id.clone(),
            client_name: client.client_name,
            redirect_uri: redirect_uri.clone(),
            code_challenge,
            scope,
            resource,
        };
        let payload_json =
            serde_json::to_string(&payload).context("serializing authorization code payload")?;
        self.app
            .db()
            .put_ephemeral_state(
                &crate::oauth_http::oauth_code_state_id(&auth::hash_token(&code)),
                crate::oauth_http::OAUTH_CODE_STATE_KIND,
                &payload_json,
                now + crate::oauth_http::OAUTH_CODE_TTL_S,
            )
            .await?;

        let mut url = url::Url::parse(&redirect_uri)
            .map_err(|_| anyhow!("redirect_uri is not a valid URL"))?;
        url.query_pairs_mut().append_pair("code", &code);
        if let Some(state) = &state {
            url.query_pairs_mut().append_pair("state", state);
        }
        Ok(url.to_string())
    }

    /// Revoke a "connected app". Callers may revoke their own grants; a
    /// super user may also revoke anyone's. Anything else — including a grant
    /// that doesn't exist — fails the same "not found" way, so a caller can't
    /// probe for other users' grant IDs.
    #[graphql(guard = "AuthGuard::new(AuthRequirement::User)")]
    async fn revoke_oauth_grant(&self, ctx: &Context<'_>, id: ID) -> Result<bool> {
        require_writable(ctx)?;
        let (caller_id, is_super) = match ctx.data_opt::<AuthInfo>() {
            Some(AuthInfo::User { id, is_super, .. }) => (id.clone(), *is_super),
            _ => return Err(anyhow!("Not authenticated")),
        };

        let grant = self
            .app
            .db()
            .get_oauth_grant(&id)
            .await?
            .ok_or_else(|| anyhow!("OAuth grant not found"))?;
        if !is_super && grant.user_id.as_deref() != Some(caller_id.as_str()) {
            return Err(anyhow!("OAuth grant not found"));
        }

        self.app.db().delete_oauth_grant(&id).await?;
        Ok(true)
    }
}

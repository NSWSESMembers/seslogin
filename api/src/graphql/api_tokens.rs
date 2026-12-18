//! API tokens for programmatic access.

use anyhow::{Result, anyhow};
use async_graphql::{Context, ID, Object, SimpleObject};
use std::marker::PhantomData;
use std::sync::Arc;

use super::auth::{AuthGuard, AuthRequirement, require_not_oauth_grant, require_writable};
use crate::app::{App, HasDb};
use crate::auth::{self, AuthInfo};
use crate::db::{self, ApiTokenStore, LocationStore};

#[derive(Debug, Clone, PartialEq)]
pub struct ApiToken {
    pub(super) rec: db::ApiToken,
}

impl ApiToken {
    pub(crate) fn new(rec: db::ApiToken) -> Self {
        Self { rec }
    }
}

#[Object]
impl ApiToken {
    async fn id(&self) -> ID {
        ID(self.rec.id.clone())
    }
    async fn name(&self) -> &str {
        &self.rec.name
    }
    async fn location_grants(&self) -> &Vec<String> {
        &self.rec.location_grants
    }
    async fn read_only(&self) -> bool {
        self.rec.read_only
    }
    async fn created_at(&self) -> i64 {
        self.rec.created_at as i64
    }
    async fn created_by_user_id(&self) -> ID {
        ID(self.rec.created_by_user_id.clone())
    }
    async fn expires_at(&self) -> Option<i64> {
        self.rec.expires_at.map(|t| t as i64)
    }
    async fn revoked_at(&self) -> Option<i64> {
        self.rec.revoked_at.map(|t| t as i64)
    }
    async fn last_used_at(&self) -> Option<i64> {
        self.rec.last_used_at.map(|t| t as i64)
    }
}

/// `QueryRoot`'s fields for this module.
pub struct ApiTokensQuery<A>(pub(super) PhantomData<A>);

#[Object]
impl<A: App + HasDb + Send + Sync + 'static> ApiTokensQuery<A> {
    #[graphql(guard = "AuthGuard::new(AuthRequirement::SuperUser)")]
    async fn api_tokens(&self, ctx: &Context<'_>) -> Result<Vec<ApiToken>> {
        let app = ctx.data_unchecked::<Arc<A>>();
        let items = app
            .db()
            .list_api_tokens(db::ListApiTokensFilter::ActiveOnly)
            .await?;
        Ok(items.into_iter().map(ApiToken::new).collect())
    }

    #[graphql(guard = "AuthGuard::new(AuthRequirement::SuperUser)")]
    async fn api_token(&self, ctx: &Context<'_>, id: ID) -> Result<ApiToken> {
        let app = ctx.data_unchecked::<Arc<A>>();
        let rec = app
            .db()
            .get_api_token(&id)
            .await?
            .ok_or_else(|| anyhow!("ApiToken with ID {:?} not found", id))?;
        Ok(ApiToken::new(rec))
    }
}

#[derive(SimpleObject)]
struct CreateApiTokenResult {
    /// The newly-created api token record (no secret).
    token: ApiToken,
    /// The plaintext secret. Returned only once at creation — never again.
    secret: String,
}

/// `MutationRoot`'s fields for this module.
pub struct ApiTokensMutation<A> {
    pub(super) app: Arc<A>,
}

#[Object]
impl<A: App + HasDb + Send + Sync + 'static> ApiTokensMutation<A> {
    #[graphql(guard = "AuthGuard::new(AuthRequirement::SuperUser)")]
    async fn create_api_token(
        &self,
        ctx: &Context<'_>,
        name: String,
        location_grants: Vec<String>,
        read_only: bool,
        expires_at: Option<i64>,
    ) -> Result<CreateApiTokenResult> {
        require_writable(ctx)?;
        require_not_oauth_grant(ctx, "Creating an API token")?;
        let user_id = match ctx.data_opt::<AuthInfo>() {
            Some(AuthInfo::User { id, .. }) => id.clone(),
            _ => return Err(anyhow!("Super user auth required")),
        };
        if name.trim().is_empty() {
            return Err(anyhow!("name is required"));
        }
        if !location_grants.is_empty() {
            let found = self
                .app
                .db()
                .get_locations(location_grants.as_slice())
                .await?;
            for (id, loc) in location_grants.iter().zip(found.iter()) {
                if loc.is_none() {
                    return Err(anyhow!("Location {:?} not found", id));
                }
            }
        }
        let expires_at = expires_at
            .and_then(|ts| u64::try_from(ts).ok())
            .filter(|&ts| ts > 0);

        let id = crate::dynamodb::new_id();
        let (secret, token_hash) = auth::generate_api_token_secret(&id);
        let rec = self
            .app
            .db()
            .create_api_token(
                &id,
                &name,
                &token_hash,
                location_grants,
                read_only,
                expires_at,
                &user_id,
            )
            .await?;

        Ok(CreateApiTokenResult {
            token: ApiToken::new(rec),
            secret,
        })
    }

    #[graphql(guard = "AuthGuard::new(AuthRequirement::SuperUser)")]
    async fn update_api_token(
        &self,
        ctx: &Context<'_>,
        id: ID,
        name: String,
        location_grants: Vec<String>,
        read_only: bool,
        expires_at: Option<i64>,
    ) -> Result<ApiToken> {
        require_writable(ctx)?;
        if name.trim().is_empty() {
            return Err(anyhow!("name is required"));
        }
        if !location_grants.is_empty() {
            let found = self
                .app
                .db()
                .get_locations(location_grants.as_slice())
                .await?;
            for (id, loc) in location_grants.iter().zip(found.iter()) {
                if loc.is_none() {
                    return Err(anyhow!("Location {:?} not found", id));
                }
            }
        }
        let expires_at = expires_at
            .and_then(|ts| u64::try_from(ts).ok())
            .filter(|&ts| ts > 0);

        self.app
            .db()
            .update_api_token(
                &id,
                db::ApiTokenUpdateShape::Fields {
                    name: &name,
                    location_grants,
                    read_only,
                    expires_at,
                },
            )
            .await?;

        let rec = self
            .app
            .db()
            .get_api_token(&id)
            .await?
            .ok_or_else(|| anyhow!("ApiToken with ID {:?} missing", id))?;
        Ok(ApiToken::new(rec))
    }

    #[graphql(guard = "AuthGuard::new(AuthRequirement::SuperUser)")]
    async fn revoke_api_token(&self, ctx: &Context<'_>, id: ID) -> Result<bool> {
        require_writable(ctx)?;
        self.app
            .db()
            .update_api_token(&id, db::ApiTokenUpdateShape::Revoke)
            .await?;
        Ok(true)
    }
}

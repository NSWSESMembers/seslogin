//! API tokens for programmatic access.

use super::auth::{AuthGuard, AuthRequirement};
use crate::app::App;
use crate::app::HasDb;
use crate::db;
use crate::db::ApiTokenStore;
use anyhow::Result;
use anyhow::anyhow;
use async_graphql::Context;
use async_graphql::ID;
use async_graphql::Object;
use std::marker::PhantomData;
use std::sync::Arc;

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

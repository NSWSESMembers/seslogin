//! Activity categories.

use super::CategoryId;
use super::auth::{AuthGuard, AuthRequirement};
use super::dataloader::DatabaseLoader;
use super::nitc_groups::NitcGroup;
use crate::app::App;
use crate::app::HasDb;
use crate::db;
use crate::db::{CategoryStore, NitcGroupStore};
use anyhow::Result;
use anyhow::anyhow;
use async_graphql::Context;
use async_graphql::ID;
use async_graphql::Object;
use async_graphql::dataloader::DataLoader;
use std::marker::PhantomData;
use std::sync::Arc;

#[derive(Debug, PartialEq)]
pub struct Category<A: App + HasDb + 'static> {
    _marker: std::marker::PhantomData<A>,
    pub rec: db::Category,
}

impl<A: App + HasDb + Send + Sync> Category<A> {
    pub fn new(rec: db::Category) -> Self {
        Self {
            _marker: Default::default(),
            rec,
        }
    }
}

impl<A: App + HasDb + Send + Sync> Clone for Category<A> {
    fn clone(&self) -> Self {
        Self {
            _marker: Default::default(),
            rec: self.rec.clone(),
        }
    }
}

#[Object]
impl<A: App + HasDb + Send + Sync + 'static> Category<A> {
    async fn id(&self) -> ID {
        async_graphql::ID(self.rec.id.clone())
    }
    async fn name(&self) -> &String {
        &self.rec.name
    }
    async fn enabled(&self) -> bool {
        self.rec.enabled
    }
    async fn is_virtual(&self) -> bool {
        self.rec.is_virtual
    }
    async fn nitc_group_id(&self) -> Option<&String> {
        self.rec.nitc_group_id.as_ref()
    }
    async fn nitc_participant_type(&self) -> Option<&String> {
        self.rec.nitc_participant_type.as_ref()
    }
    /// The kiosk group the category appears under, e.g. "Training".
    async fn group_name(&self) -> Option<&String> {
        self.rec.group_name.as_ref()
    }
    /// The short name the kiosk shows, e.g. "AIIMS".
    async fn short_name(&self) -> Option<&String> {
        self.rec.short_name.as_ref()
    }
    /// The kiosk icon's name, e.g. "aiims". Only the name: no image is served.
    async fn icon(&self) -> Option<&String> {
        self.rec.icon.as_ref()
    }
    async fn nitc_group(&self, ctx: &Context<'_>) -> Result<Option<NitcGroup<A>>> {
        let Some(ref gid) = self.rec.nitc_group_id else {
            return Ok(None);
        };
        let app = ctx.data_unchecked::<Arc<A>>();
        Ok(app.db().get_nitc_group(gid).await?.map(NitcGroup::new))
    }

    async fn created_at(&self) -> i64 {
        self.rec.created_at as i64
    }

    async fn updated_at(&self) -> i64 {
        self.rec.updated_at as i64
    }
}

/// `QueryRoot`'s fields for this module.
pub struct CategoriesQuery<A>(pub(super) PhantomData<A>);

#[Object]
impl<A: App + HasDb + Send + Sync + 'static> CategoriesQuery<A> {
    #[graphql(guard = "AuthGuard::new(AuthRequirement::Authenticated)")]
    async fn category(
        &self,
        ctx: &Context<'_>,
        #[graphql(desc = "ID for the category to look up")] id: ID,
    ) -> Result<Category<A>> {
        if id.is_empty() {
            return Err(anyhow!("Category ID cannot be empty"));
        }
        let loader = ctx.data_unchecked::<DataLoader<DatabaseLoader<A>>>();
        let item = loader
            .load_one(CategoryId(id.clone()))
            .await
            .map_err(|e| anyhow!("Failed to load category via DataLoader: {}", e))?
            .flatten()
            .ok_or_else(|| anyhow!("Category with ID {:?} missing", id))?;

        Ok(item)
    }

    // Edit links need this to populate their category picker. The list is global
    // and carries no location scoping, so widening it to link tokens leaks nothing
    // about the period, the member, or their unit. Ordered `PeriodLink` first only
    // so an unauthenticated caller gets the clearer "Must be authenticated".
    #[graphql(
        guard = "AuthGuard::new(AuthRequirement::PeriodLink).or(AuthGuard::new(AuthRequirement::Authenticated)).or(AuthGuard::new(AuthRequirement::Member))"
    )]
    async fn categories(&self, ctx: &Context<'_>) -> Result<Vec<Category<A>>> {
        let app = ctx.data_unchecked::<Arc<A>>();
        let items = app.db().list_categories().await?;
        Ok(items.into_iter().map(Category::new).collect())
    }
}

//! NITC groups.

use super::auth::{AuthGuard, AuthRequirement};
use super::ses_reference::SesNonIncidentTag;
use crate::app::App;
use crate::app::HasDb;
use crate::db;
use crate::db::NitcGroupStore;
use anyhow::Result;
use anyhow::anyhow;
use async_graphql::Context;
use async_graphql::ID;
use async_graphql::Object;
use std::marker::PhantomData;
use std::sync::Arc;

pub struct NitcGroup<A: App + HasDb + Send + Sync> {
    _marker: std::marker::PhantomData<A>,
    pub rec: db::NitcGroup,
}

impl<A: App + HasDb + Send + Sync> NitcGroup<A> {
    pub fn new(rec: db::NitcGroup) -> Self {
        Self {
            _marker: Default::default(),
            rec,
        }
    }
}

#[Object]
impl<A: App + HasDb + Send + Sync + 'static> NitcGroup<A> {
    async fn id(&self) -> &str {
        &self.rec.id
    }

    async fn nitc_type(&self) -> &str {
        &self.rec.nitc_type
    }

    async fn ses_tags(&self, ctx: &Context<'_>) -> Result<Vec<SesNonIncidentTag>> {
        let app = ctx.data_unchecked::<Arc<A>>();
        let tag_ids: std::collections::HashSet<i32> =
            self.rec.nitc_tag_ids.iter().copied().collect();
        let all_tags = app.db().list_nitc_tags().await?;
        let mut tags: Vec<SesNonIncidentTag> = all_tags
            .into_iter()
            .filter(|t| tag_ids.contains(&t.id))
            .map(|t| SesNonIncidentTag {
                id: t.id,
                name: t.name,
                primary_activity_name: t.primary_activity_name,
            })
            .collect();
        tags.sort_by_key(|t| t.id);
        Ok(tags)
    }

    async fn created_at(&self) -> Option<i64> {
        self.rec.created_at.map(|t| t as i64)
    }

    async fn updated_at(&self) -> Option<i64> {
        self.rec.updated_at.map(|t| t as i64)
    }
}

/// `QueryRoot`'s fields for this module.
pub struct NitcGroupsQuery<A>(pub(super) PhantomData<A>);

#[Object]
impl<A: App + HasDb + Send + Sync + 'static> NitcGroupsQuery<A> {
    #[graphql(guard = "AuthGuard::new(AuthRequirement::SuperUser)")]
    async fn nitc_groups(&self, ctx: &Context<'_>) -> Result<Vec<NitcGroup<A>>> {
        let app = ctx.data_unchecked::<Arc<A>>();
        let items = app.db().list_nitc_groups().await?;
        Ok(items.into_iter().map(NitcGroup::new).collect())
    }

    #[graphql(guard = "AuthGuard::new(AuthRequirement::SuperUser)")]
    async fn nitc_group(
        &self,
        ctx: &Context<'_>,
        #[graphql(desc = "ID for the NITC group to look up")] id: ID,
    ) -> Result<NitcGroup<A>> {
        let app = ctx.data_unchecked::<Arc<A>>();
        app.db()
            .get_nitc_group(&id)
            .await?
            .map(NitcGroup::new)
            .ok_or_else(|| anyhow!("NitcGroup with ID {:?} not found", id))
    }
}

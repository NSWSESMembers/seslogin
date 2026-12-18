//! Activity categories.

#![allow(clippy::too_many_arguments)]

use anyhow::{Result, anyhow};
use async_graphql::dataloader::DataLoader;
use async_graphql::{Context, ID, MaybeUndefined, Object};
use std::marker::PhantomData;
use std::sync::Arc;

use super::auth::{AuthGuard, AuthRequirement};
use super::dataloader::DatabaseLoader;
use super::nitc_groups::NitcGroup;
use super::{CategoryId, NitcGroupId};
use crate::app::{App, HasDb};
use crate::db::{self, CategoryStore};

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
        let loader = ctx.data_unchecked::<DataLoader<DatabaseLoader<A>>>();
        Ok(loader
            .load_one(NitcGroupId(gid.clone()))
            .await
            .map_err(|e| anyhow!("Failed to load NITC group via DataLoader: {}", e))?
            .map(NitcGroup::new))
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

/// Apply a three-state argument to a stored optional value: omitted keeps it, null or
/// an empty string clears it, anything else replaces it.
fn merge_display(arg: MaybeUndefined<String>, current: Option<String>) -> Option<String> {
    match arg {
        MaybeUndefined::Undefined => current,
        MaybeUndefined::Null => None,
        MaybeUndefined::Value(v) => Some(v).filter(|s| !s.is_empty()),
    }
}

/// `MutationRoot`'s fields for this module.
pub struct CategoriesMutation<A> {
    pub(super) app: Arc<A>,
}

#[Object]
impl<A: App + HasDb + Send + Sync + 'static> CategoriesMutation<A> {
    #[graphql(guard = "AuthGuard::new(AuthRequirement::SuperUser)")]
    async fn create_category(
        &self,
        name: String,
        is_virtual: bool,
        nitc_group_id: Option<String>,
        nitc_participant_type: Option<String>,
        #[graphql(desc = "Kiosk group the category appears under, e.g. \"Training\".")]
        group_name: Option<String>,
        #[graphql(desc = "Short name the kiosk shows, e.g. \"AIIMS\".")] short_name: Option<String>,
        #[graphql(desc = "Kiosk icon name, e.g. \"aiims\".")] icon: Option<String>,
    ) -> Result<Category<A>> {
        let nitc_group_id = nitc_group_id.as_deref().filter(|s| !s.is_empty());
        let nitc_participant_type = nitc_participant_type.as_deref().filter(|s| !s.is_empty());
        let display = db::CategoryDisplay {
            group_name: group_name.filter(|s| !s.is_empty()),
            short_name: short_name.filter(|s| !s.is_empty()),
            icon: icon.filter(|s| !s.is_empty()),
        };
        let item = self
            .app
            .db()
            .create_category(
                None,
                &name,
                is_virtual,
                nitc_group_id,
                nitc_participant_type,
                &display,
            )
            .await?;
        Ok(Category::new(item))
    }

    #[graphql(guard = "AuthGuard::new(AuthRequirement::SuperUser)")]
    async fn update_category(
        &self,
        id: ID,
        name: String,
        enabled: bool,
        is_virtual: bool,
        nitc_group_id: Option<String>,
        nitc_participant_type: Option<String>,
        #[graphql(
            desc = "Kiosk group name. Omit to leave unchanged, null (or empty) to clear, or a string to set."
        )]
        group_name: MaybeUndefined<String>,
        #[graphql(
            desc = "Short display name. Omit to leave unchanged, null (or empty) to clear, or a string to set."
        )]
        short_name: MaybeUndefined<String>,
        #[graphql(
            desc = "Icon name. Omit to leave unchanged, null (or empty) to clear, or a string to set."
        )]
        icon: MaybeUndefined<String>,
    ) -> Result<Category<A>> {
        let nitc_group_id = nitc_group_id.as_deref().filter(|s| !s.is_empty());
        let nitc_participant_type = nitc_participant_type.as_deref().filter(|s| !s.is_empty());
        // The display fields are three-state, so an omitted one keeps what is stored.
        // The storage layer replaces all three, hence the read-back.
        let current = self
            .app
            .db()
            .get_categories(&[&id])
            .await?
            .into_iter()
            .next()
            .flatten()
            .ok_or_else(|| anyhow!("Category with ID {:?} missing", id))?;
        let display = db::CategoryDisplay {
            group_name: merge_display(group_name, current.group_name),
            short_name: merge_display(short_name, current.short_name),
            icon: merge_display(icon, current.icon),
        };
        self.app
            .db()
            .update_category(
                &id,
                &name,
                enabled,
                is_virtual,
                nitc_group_id,
                nitc_participant_type,
                &display,
            )
            .await?;

        let rec = self.app.db().get_categories(&[&id]).await?;
        Ok(Category::new(rec.into_iter().next().flatten().ok_or_else(
            || anyhow!("Category with ID {:?} missing", id),
        )?))
    }
}

#[cfg(test)]
mod category_display_tests {
    use super::*;

    #[test]
    fn merge_display_is_three_state() {
        let cur = || Some("old".to_string());
        assert_eq!(merge_display(MaybeUndefined::Undefined, cur()), cur());
        assert_eq!(merge_display(MaybeUndefined::Null, cur()), None);
        assert_eq!(
            merge_display(MaybeUndefined::Value(String::new()), cur()),
            None
        );
        assert_eq!(
            merge_display(MaybeUndefined::Value("new".into()), cur()),
            Some("new".to_string())
        );
    }
}

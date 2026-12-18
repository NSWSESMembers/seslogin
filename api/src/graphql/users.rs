//! Admin site users: their own settings, and user administration.

use super::auth::{AuthGuard, AuthRequirement};
use super::dataloader::DatabaseLoader;
use super::locations::Location;
use super::oauth_grants::OAuthGrant;
use super::passkeys::PasskeyInfo;
use super::{LocationId, UserId};
use crate::app::App;
use crate::app::HasDb;
use crate::auth::AuthInfo;
use crate::db;
use crate::db::{LocationStore, OAuthGrantStore, PasskeyStore, UserStore};
use anyhow::Result;
use anyhow::anyhow;
use async_graphql::Context;
use async_graphql::ID;
use async_graphql::Object;
use async_graphql::dataloader::DataLoader;
use std::marker::PhantomData;
use std::sync::Arc;

#[derive(Debug, PartialEq)]
pub struct User<A: App + HasDb + Send + Sync> {
    _marker: std::marker::PhantomData<A>,
    pub(super) rec: db::User,
}

impl<A: App + HasDb + Send + Sync> User<A> {
    pub fn new(rec: db::User) -> Self {
        Self {
            _marker: Default::default(),
            rec,
        }
    }
}

impl<A: App + HasDb + Send + Sync> Clone for User<A> {
    fn clone(&self) -> Self {
        Self {
            _marker: Default::default(),
            rec: self.rec.clone(),
        }
    }
}

#[Object]
impl<A: App + HasDb + Send + Sync + 'static> User<A> {
    async fn id(&self) -> ID {
        async_graphql::ID(self.rec.id.clone())
    }
    async fn email(&self) -> &str {
        &self.rec.email
    }
    /// defaults to false if missing
    async fn is_super(&self) -> bool {
        self.rec.is_super
    }
    async fn is_dev(&self) -> bool {
        self.rec.is_dev
    }
    async fn enabled(&self) -> bool {
        self.rec.enabled
    }
    async fn disaggregate_virtual_periods(&self) -> bool {
        self.rec.disaggregate_virtual_periods
    }

    async fn access_time(&self) -> Option<i64> {
        self.rec.access_time.map(|t| t as i64)
    }

    async fn created_at(&self) -> i64 {
        self.rec.created_at as i64
    }

    async fn updated_at(&self) -> i64 {
        self.rec.updated_at as i64
    }

    async fn email_summary_location_ids(&self) -> Vec<String> {
        self.rec
            .email_config
            .iter()
            .filter_map(|(loc_id, val)| {
                val.as_object()
                    .filter(|m| m.contains_key("daily"))
                    .map(|_| loc_id.clone())
            })
            .collect()
    }

    /// Locations this user has opted into the weekly badge digest email for.
    /// See `badge_digest.rs`'s `weekly_badge_opted_in_location_ids`, which
    /// reads the same `email_config` shape — keep them in sync.
    async fn badge_weekly_digest_location_ids(&self) -> Vec<String> {
        self.rec
            .email_config
            .iter()
            .filter_map(|(loc_id, val)| {
                val.as_object()
                    .filter(|m| m.contains_key("weekly_badge"))
                    .map(|_| loc_id.clone())
            })
            .collect()
    }

    /// Locations this user has opted into the daily membership changes email
    /// for. See `change_digest_job.rs`'s `daily_changes_opted_in_location_ids`,
    /// which reads the same `email_config` shape — keep them in sync.
    async fn daily_changes_location_ids(&self) -> Vec<String> {
        self.rec
            .email_config
            .iter()
            .filter_map(|(loc_id, val)| {
                val.as_object()
                    .filter(|m| m.contains_key("daily_changes"))
                    .map(|_| loc_id.clone())
            })
            .collect()
    }

    async fn location_grant_ids(&self) -> Vec<ID> {
        self.rec
            .location_grants
            .iter()
            .map(|id| ID(id.clone()))
            .collect()
    }

    /// Locations where the user is Read only (can view but not change).
    async fn read_only_location_grant_ids(&self) -> Vec<ID> {
        self.rec
            .location_read_only_grants
            .iter()
            .map(|id| ID(id.clone()))
            .collect()
    }

    async fn locations(&self, ctx: &Context<'_>) -> Result<Vec<Location<A>>> {
        if self.rec.is_super {
            // superusers have access to all locations, so fetch full list of locations
            let app = ctx.data_unchecked::<Arc<A>>();
            let items = app
                .db()
                .list_locations(crate::db::ListLocationsFilter::EnabledOnly)
                .await?;

            return Ok(items.into_iter().map(|rec| Location::new_db(rec)).collect());
        }

        // all other users we list only the units they have grants for: admin
        // locations first, then read-only ones, without duplicates
        let mut locations: Vec<String> = Vec::new();
        for id in self
            .rec
            .location_grants
            .iter()
            .chain(self.rec.location_read_only_grants.iter())
        {
            if !locations.contains(id) {
                locations.push(id.clone());
            }
        }

        let loader = ctx.data_unchecked::<DataLoader<DatabaseLoader<A>>>();
        let loaded_locations = loader
            .load_many(
                locations
                    .iter()
                    .map(|s| LocationId(ID(s.clone())))
                    .collect::<Vec<LocationId>>(),
            )
            .await
            .map_err(|e| anyhow!("Failed to load locations via DataLoader: {}", e))?;
        locations
            .iter()
            .map(|s| {
                loaded_locations
                    .get(&LocationId(ID(s.clone())))
                    .cloned()
                    .flatten()
                    .ok_or_else(|| anyhow!("Location with ID {} missing", s))
            })
            .collect::<Result<Vec<Location<A>>>>()
    }

    #[graphql(guard = "AuthGuard::new(AuthRequirement::User)")]
    async fn passkeys(&self, ctx: &Context<'_>) -> Result<Vec<PasskeyInfo>> {
        let app = ctx.data_unchecked::<Arc<A>>();
        let creds = app
            .db()
            .list_webauthn_credentials_by_owner(&db::PasskeyOwner::User(self.rec.id.clone()))
            .await?;
        Ok(creds
            .into_iter()
            .map(|c| PasskeyInfo {
                id: c.id,
                name: c.name,
                created_at: c.created_at as i64,
                last_used_at: c.last_used_at.map(|t| t as i64),
            })
            .collect())
    }

    /// This user's connected apps (OAuth grants) — the "Connected apps"
    /// list. Only the user themselves or a super user may see it, same as
    /// `user(id)`. Filters out anything already past its TTL (DynamoDB's
    /// deletion lags behind expiry), newest first.
    #[graphql(guard = "AuthGuard::new(AuthRequirement::User)")]
    async fn oauth_grants(&self, ctx: &Context<'_>) -> Result<Vec<OAuthGrant>> {
        match ctx.data_opt::<AuthInfo>() {
            Some(AuthInfo::User { id, is_super, .. }) => {
                if !is_super && *id != self.rec.id {
                    return Err(anyhow!("Not authorized to query other users' OAuth grants"));
                }
            }
            _ => return Err(anyhow!("Not authorized to query OAuth grants")),
        }

        let app = ctx.data_unchecked::<Arc<A>>();
        let now = crate::clock::now_sec();
        let mut grants = app
            .db()
            .list_oauth_grants_by_user(&self.rec.id)
            .await?
            .into_iter()
            .filter(|g| g.expires_at > now && g.refresh_expires_at > now)
            // Tally's short-lived sign-in grants are not apps the user connected.
            .filter(|g| g.scope != crate::oauth::TALLY_SIGN_IN_SCOPE)
            .collect::<Vec<_>>();
        grants.sort_by_key(|g| std::cmp::Reverse(g.created_at));
        Ok(grants.into_iter().map(OAuthGrant::new).collect())
    }
}

/// `QueryRoot`'s fields for this module.
pub struct UsersQuery<A>(pub(super) PhantomData<A>);

#[Object]
impl<A: App + HasDb + Send + Sync + 'static> UsersQuery<A> {
    #[graphql(guard = "AuthGuard::new(AuthRequirement::Authenticated)")]
    async fn user(
        &self,
        ctx: &Context<'_>,
        #[graphql(desc = "ID for the user to look up")] id: Option<ID>,
    ) -> Result<User<A>> {
        let auth = ctx.data_opt::<AuthInfo>();
        let user_id = match id {
            Some(id) => id.to_string(),
            None => match auth {
                Some(AuthInfo::User { id, .. }) => id.to_string(),
                Some(AuthInfo::Session { .. })
                | Some(AuthInfo::ApiToken { .. })
                | Some(AuthInfo::PeriodLink { .. })
                | Some(AuthInfo::Member { .. }) => {
                    return Err(anyhow!("Sessions cannot query without user ID"));
                }
                None => {
                    return Err(anyhow!("Cannot query without user ID if not logged in"));
                }
            },
        };

        if user_id.is_empty() {
            return Err(anyhow!("User ID cannot be empty"));
        }

        // Non-super users may only query their own record. Sessions, API tokens and
        // edit links have no associated user record, so they may not query users.
        match auth {
            Some(AuthInfo::User { id, is_super, .. }) => {
                if !is_super && *id != user_id {
                    return Err(anyhow!("Not authorized to query other users"));
                }
            }
            Some(AuthInfo::Session { .. })
            | Some(AuthInfo::ApiToken { .. })
            | Some(AuthInfo::PeriodLink { .. })
            | Some(AuthInfo::Member { .. }) => {
                return Err(anyhow!("Not authorized to query users"));
            }
            None => return Err(anyhow!("Cannot query users if not logged in")),
        }

        let loader = ctx.data_unchecked::<DataLoader<DatabaseLoader<A>>>();
        let rec = loader
            .load_one(UserId(ID(user_id.clone())))
            .await
            .map_err(|e| anyhow!("Failed to load user via DataLoader: {}", e))?
            .flatten()
            .ok_or_else(|| anyhow!("User with ID {} missing", user_id))?;

        Ok(rec)
    }

    #[graphql(guard = "AuthGuard::new(AuthRequirement::SuperUser)")]
    async fn users(&self, ctx: &Context<'_>) -> Result<Vec<User<A>>> {
        let app = ctx.data_unchecked::<Arc<A>>();
        let items = app.db().list_users().await?;
        Ok(items.into_iter().map(|rec| User::new(rec)).collect())
    }
}

//! Admin site users: their own settings, and user administration.

#![allow(clippy::too_many_arguments)]

use anyhow::{Result, anyhow};
use async_graphql::dataloader::DataLoader;
use async_graphql::{Context, ID, Object};
use std::marker::PhantomData;
use std::sync::Arc;

use super::auth::{AuthGuard, AuthRequirement, require_location_access, require_writable};
use super::dataloader::DatabaseLoader;
use super::locations::Location;
use super::oauth_grants::OAuthGrant;
use super::passkeys::PasskeyInfo;
use super::{LocationId, UserId};
use crate::app::{App, HasDb};
use crate::auth::AuthInfo;
use crate::db::{self, LocationStore, OAuthGrantStore, PasskeyStore, UserStore};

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

/// `MutationRoot`'s fields for this module.
pub struct UsersMutation<A> {
    pub(super) app: Arc<A>,
}

impl<A: App + HasDb + Send + Sync + 'static> UsersMutation<A> {
    /// Refuse an email another user has. Email-code sign-in refuses an address more than
    /// one user has, and can't say so, so a duplicate silently locks them all out.
    ///
    /// Ignores case, and counts disabled users, as sign-in does. `exclude_user_id` is the
    /// user being updated. This is a check before the write, not a constraint: two
    /// requests at the same moment could both pass, which the daily `db_check` would
    /// report.
    async fn ensure_email_available(
        &self,
        email: &str,
        exclude_user_id: Option<&str>,
    ) -> Result<()> {
        let key = db::email_key(email);
        let holder = self
            .app
            .db()
            .list_users()
            .await?
            .into_iter()
            .find(|u| Some(u.id.as_str()) != exclude_user_id && db::email_key(&u.email) == key);
        if let Some(holder) = holder {
            let disabled = if holder.enabled { "" } else { " (disabled)" };
            return Err(anyhow!(
                "A user with the email {} already exists{disabled}. Edit that user instead.",
                holder.email
            ));
        }
        Ok(())
    }

    /// Validate the two per-location grant lists of a user: every location must exist,
    /// and no location may appear in both (a user is Admin or Read only at a location,
    /// never both).
    async fn validate_user_grants(&self, admin: &[String], read_only: &[String]) -> Result<()> {
        if let Some(id) = admin.iter().find(|id| read_only.contains(id)) {
            return Err(anyhow!(
                "Location {:?} cannot be both an admin and a read-only grant",
                id
            ));
        }
        for grants in [admin, read_only] {
            if grants.is_empty() {
                continue;
            }
            let found = self.app.db().get_locations(grants).await?;
            for (id, loc) in grants.iter().zip(found.iter()) {
                if loc.is_none() {
                    return Err(anyhow!("Location {:?} not found", id));
                }
            }
        }
        Ok(())
    }
}

#[Object]
impl<A: App + HasDb + Send + Sync + 'static> UsersMutation<A> {
    #[graphql(guard = "AuthGuard::new(AuthRequirement::SuperUser)")]
    async fn create_user(
        &self,
        email: String,
        is_super: bool,
        #[graphql(desc = "Locations where the user is an Admin (read and write).")]
        location_grants: Vec<String>,
        #[graphql(
            desc = "Locations where the user is Read only: can view but not change. Must not \
                    overlap `locationGrants`. Omitted means none."
        )]
        read_only_location_grants: Option<Vec<String>>,
    ) -> Result<User<A>> {
        let read_only_location_grants = read_only_location_grants.unwrap_or_default();
        self.validate_user_grants(&location_grants, &read_only_location_grants)
            .await?;
        let email = email.trim();
        self.ensure_email_available(email, None).await?;
        let rec = self
            .app
            .db()
            .create_user(email, is_super, location_grants, read_only_location_grants)
            .await?;

        // TODO: email user with setup instructions

        Ok(User::new(rec))
    }

    #[graphql(guard = "AuthGuard::new(AuthRequirement::SuperUser)")]
    async fn update_user(
        &self,
        id: ID,
        email: String,
        is_super: bool,
        is_dev: bool,
        enabled: bool,
        #[graphql(desc = "Locations where the user is an Admin (read and write).")]
        location_grants: Vec<String>,
        #[graphql(
            desc = "Locations where the user is Read only: can view but not change. Must not \
                    overlap `locationGrants`. Omitted leaves the user's existing read-only \
                    locations unchanged."
        )]
        read_only_location_grants: Option<Vec<String>>,
    ) -> Result<User<A>> {
        let db = self.app.db();
        let stored = db
            .get_users(&[&id])
            .await?
            .into_iter()
            .next()
            .flatten()
            .ok_or_else(|| anyhow!("User with ID {:?} missing", id))?;

        // When the read-only list is omitted it stays as stored, so the new admin list
        // must still be checked against the stored one.
        let effective_read_only = match &read_only_location_grants {
            Some(grants) => grants.clone(),
            None if location_grants.is_empty() => Vec::new(),
            None => stored.location_read_only_grants,
        };
        self.validate_user_grants(&location_grants, &effective_read_only)
            .await?;

        let email = email.trim();
        // Only a change of email needs the check: without this, two users who already
        // share one could not be edited or disabled to sort it out.
        if email != stored.email {
            self.ensure_email_available(email, Some(id.as_str()))
                .await?;
        }
        db.update_user(
            &id,
            db::UserUpdateShape::Fields {
                email,
                is_super,
                is_dev,
                enabled,
                location_grants,
                location_read_only_grants: read_only_location_grants,
            },
        )
        .await?;

        let rec = self.app.db().get_users(&[&id]).await?;

        Ok(User::new(
            rec.into_iter()
                .next()
                .flatten()
                .ok_or_else(|| anyhow!("User with ID {:?} missing", id))?,
        ))
    }

    #[graphql(guard = "AuthGuard::new(AuthRequirement::User)")]
    async fn update_my_email_config(
        &self,
        ctx: &Context<'_>,
        daily_location_ids: Vec<String>,
        // Omitting weekly_badge_location_ids or daily_changes_location_ids
        // leaves that subscription list unchanged — same reasoning as
        // updateLocation's nitc_complete_on_export/gamification_enabled: this
        // one mutation backs three independent settings pages (daily email,
        // weekly badge digest, daily membership changes), and making these
        // required would mean a save from one page (which knows nothing about
        // the others' locations) silently wipes them, since the resolver
        // would otherwise have to build the whole email_config from scratch
        // on every call.
        weekly_badge_location_ids: Option<Vec<String>>,
        daily_changes_location_ids: Option<Vec<String>>,
    ) -> Result<User<A>> {
        require_writable(ctx)?;
        let user_id = match ctx.data_opt::<AuthInfo>() {
            Some(AuthInfo::User { id, .. }) => id.clone(),
            _ => return Err(anyhow!("User auth required")),
        };

        // Daily is always fully replaced by daily_location_ids (unchanged,
        // existing behaviour — its one caller always knows its full desired
        // list). The other two are only touched when explicitly provided;
        // when omitted, carry forward whatever locations currently have them
        // set so a save of another setting can't drop them. Carried-forward
        // ids are re-filtered against the caller's current grants (like
        // activity_summary's own daily-summary read path) rather than
        // hard-erroring like the explicit-list path below, so a save the
        // user *is* making can't be blocked by a stale entry for a location
        // they've since lost access to.
        let existing_email_config =
            if weekly_badge_location_ids.is_none() || daily_changes_location_ids.is_none() {
                self.app
                    .db()
                    .get_users(&[&user_id])
                    .await?
                    .into_iter()
                    .next()
                    .flatten()
                    .ok_or_else(|| anyhow!("User missing"))?
                    .email_config
            } else {
                Default::default()
            };
        let preserved = |key: &str| -> Vec<String> {
            existing_email_config
                .iter()
                .filter_map(|(loc_id, val)| {
                    val.as_object()
                        .filter(|m| m.contains_key(key))
                        .map(|_| loc_id.clone())
                })
                .filter(|loc_id| require_location_access(ctx, loc_id).is_ok())
                .collect()
        };

        // Explicit lists get the same hard-error-on-no-access rule as
        // daily_location_ids: only allow configuring emails for locations the
        // caller can access, otherwise this becomes a push channel for
        // cross-tenant data.
        let mut settings: Vec<(&str, Vec<String>)> = vec![("daily", daily_location_ids)];
        for (key, explicit) in [
            ("weekly_badge", weekly_badge_location_ids),
            ("daily_changes", daily_changes_location_ids),
        ] {
            match explicit {
                Some(loc_ids) => settings.push((key, loc_ids)),
                None => settings.push((key, preserved(key))),
            }
        }
        let mut email_config = serde_json::Map::new();
        for (key, loc_ids) in settings {
            for loc_id in loc_ids {
                require_location_access(ctx, &loc_id)?;
                email_config
                    .entry(loc_id)
                    .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()))
                    .as_object_mut()
                    .expect("just inserted as an object")
                    .insert(key.to_string(), serde_json::Value::String("1".to_string()));
            }
        }
        self.app
            .db()
            .update_user(&user_id, db::UserUpdateShape::EmailConfig { email_config })
            .await?;

        let rec = self
            .app
            .db()
            .get_users(&[&user_id])
            .await?
            .into_iter()
            .next()
            .flatten()
            .ok_or_else(|| anyhow!("User missing after update"))?;
        Ok(User::new(rec))
    }

    #[graphql(guard = "AuthGuard::new(AuthRequirement::User)")]
    async fn update_my_disaggregate_virtual_periods(
        &self,
        ctx: &Context<'_>,
        value: bool,
    ) -> Result<User<A>> {
        require_writable(ctx)?;
        let user_id = match ctx.data_opt::<AuthInfo>() {
            Some(AuthInfo::User { id, .. }) => id.clone(),
            _ => return Err(anyhow!("User auth required")),
        };

        self.app
            .db()
            .update_user(
                &user_id,
                db::UserUpdateShape::DisaggregateVirtualPeriods { value },
            )
            .await?;

        let rec = self
            .app
            .db()
            .get_users(&[&user_id])
            .await?
            .into_iter()
            .next()
            .flatten()
            .ok_or_else(|| anyhow!("User missing after update"))?;
        Ok(User::new(rec))
    }
}

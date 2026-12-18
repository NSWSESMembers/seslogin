//! Locations.

#![allow(clippy::too_many_arguments)]

use anyhow::{Result, anyhow};
use async_graphql::connection::{Connection, EmptyFields};
use async_graphql::dataloader::DataLoader;
use async_graphql::{Context, Enum, ID, Object, SimpleObject};
use std::marker::PhantomData;
use std::sync::Arc;
use tracing::warn;

use super::LocationId;
use super::audit_log::{self, AuditEntityType, AuditEntryConnection};
use super::auth::{
    AuthGuard, AuthRequirement, can_write_location, require_location_access,
    require_location_write_access, require_writable,
};
use super::dashboard::{LocationBadgeLeaderboardEntry, LocationDashboardSummary};
use super::dataloader::DatabaseLoader;
use super::pagination::{build_connection, pagination_args};
use super::people::Person;
use super::periods::{
    DEFAULT_PERIOD_PAGE_SIZE, MAX_PERIOD_PAGE_SIZE, Period, decode_period_cursor,
    encode_period_cursor,
};
use super::reports::{
    CategoryMemberPeriodSummary, CategoryPeriodSummary, DayCategoryPeriodSummary,
    DayMemberPeriodSummary, MemberCategoryPeriodSummary, MemberPeriodSummary,
};
use super::sessions::{Session, require_unit_admin_user};
use crate::app::{App, HasDb, HasQueues};
use crate::db::{
    self, ListSessionsQuery, LocationStore, PeriodStore, PersonStore, SessionStore, UserStore,
};
use crate::queue::Handler as _;

/// A user's role at one unit.
#[derive(Enum, Copy, Clone, Debug, PartialEq, Eq)]
pub enum LocationUserRole {
    /// Can view and change the unit.
    Admin,
    /// Can view the unit but not change it.
    ReadOnly,
}

/// An enabled user with a role at a unit, as `Location.usersWithAccess` lists them.
#[derive(SimpleObject, Clone, Debug)]
pub struct LocationUser {
    pub id: ID,
    pub email: String,
    pub role: LocationUserRole,
}

#[derive(Debug, PartialEq)]
pub struct Location<A: App + HasDb + 'static> {
    _marker: std::marker::PhantomData<A>,
    pub(super) rec: db::Location,
}

impl<A: App + HasDb + Send + Sync> Location<A> {
    pub fn new_db(rec: db::Location) -> Self {
        Self {
            _marker: Default::default(),
            rec,
        }
    }
}

impl<A: App + HasDb + Send + Sync> Clone for Location<A> {
    fn clone(&self) -> Self {
        Location::new_db(self.rec.clone())
    }
}

#[Object]
impl<A: App + HasDb + Send + Sync> Location<A> {
    async fn id(&self) -> ID {
        ID(self.rec.id.clone())
    }
    async fn name(&self) -> String {
        self.rec.name.clone()
    }
    async fn enabled(&self) -> bool {
        self.rec.enabled
    }
    /// Whether the current caller may make changes at this location. False for Read
    /// only users, so a client can hide edit controls rather than let them fail.
    async fn viewer_can_edit(&self, ctx: &Context<'_>) -> bool {
        can_write_location(ctx, &self.rec.id)
    }
    /// A record of changes made at this location — who changed what, and when — newest
    /// first. Visible to every user with access to the location, Admin or Read only (and
    /// super users); kiosks, API tokens and edit links are refused. A member moved between
    /// locations appears in the log of both. Global records (users, categories, …) are
    /// not here; they are in `Query.auditLog`, for super users.
    async fn audit_log(
        &self,
        ctx: &Context<'_>,
        first: Option<i32>,
        after: Option<String>,
        last: Option<i32>,
        before: Option<String>,
        #[graphql(
            desc = "Only entries about this kind of record",
            deprecation = "Use `entityTypes`"
        )]
        entity_type: Option<AuditEntityType>,
        #[graphql(desc = "Only entries about any of these kinds of record. Omitted or \
                          empty means every kind")]
        entity_types: Option<Vec<AuditEntityType>>,
    ) -> Result<AuditEntryConnection<A>> {
        audit_log::location_audit_log(
            ctx,
            &self.rec.id,
            first,
            after,
            last,
            before,
            audit_log::merge_entity_types(entity_type, entity_types),
        )
        .await
    }
    async fn nitc_enabled(&self) -> Option<i64> {
        self.rec.nitc_enabled.map(|ts| ts as i64)
    }
    /// Whether NITC events exported for this location are marked completed in SES.
    async fn nitc_complete_on_export(&self) -> bool {
        self.rec.nitc_complete_on_export
    }
    /// Whether members of this location earn badges.
    async fn gamification_enabled(&self) -> bool {
        self.rec.gamification_enabled
    }
    /// Whether members of this location are emailed each morning about the badges they
    /// earned and the trophies they took. Needs gamification on too.
    async fn badge_emails_enabled(&self) -> bool {
        self.rec.badge_emails_enabled
    }
    /// Whether anyone still signed in here after 12 hours is emailed a link to enter
    /// their finish time. In beta.
    async fn sign_out_reminders_enabled(&self) -> bool {
        self.rec.sign_out_reminders_enabled
    }
    async fn ses_api_headquarters_id(&self) -> Option<String> {
        self.rec.ses_api_headquarters_id.clone()
    }
    async fn last_successful_member_sync(&self) -> Option<i64> {
        self.rec.last_successful_member_sync.map(|t| t as i64)
    }
    // The fields below are a unit's SES details. Like `people`, they need access to
    // this location, and never a kiosk's, API tokens and users only.

    /// The unit's SES code. Users and API tokens with access to this location only.
    #[graphql(guard = "AuthGuard::new(AuthRequirement::UserOrApiToken)")]
    async fn code(&self, ctx: &Context<'_>) -> Result<Option<String>> {
        require_location_access(ctx, &self.rec.id)?;
        Ok(self.rec.ses_details.code.clone())
    }
    /// The SES zone this unit is in, itself a location. Units only. Same access as
    /// `code`; the zone's own fields keep their own checks.
    #[graphql(guard = "AuthGuard::new(AuthRequirement::UserOrApiToken)")]
    async fn zone(&self, ctx: &Context<'_>) -> Result<Option<Location<A>>> {
        require_location_access(ctx, &self.rec.id)?;
        let Some(zone_id) = &self.rec.ses_details.zone_location_id else {
            return Ok(None);
        };
        let loader = ctx.data_unchecked::<DataLoader<DatabaseLoader<A>>>();
        Ok(loader
            .load_one(LocationId(ID(zone_id.clone())))
            .await
            .map_err(|e| anyhow!("Failed to load location via DataLoader: {}", e))?
            .flatten())
    }
    /// The SES intranet directory entity this unit resolved to. Same access as `code`.
    #[graphql(guard = "AuthGuard::new(AuthRequirement::UserOrApiToken)")]
    async fn ses_directory_entity_id(&self, ctx: &Context<'_>) -> Result<Option<String>> {
        require_location_access(ctx, &self.rec.id)?;
        Ok(self.rec.directory_details.entity_id.clone())
    }
    async fn created_at(&self) -> i64 {
        self.rec.created_at as i64
    }
    async fn updated_at(&self) -> i64 {
        self.rec.updated_at as i64
    }
    async fn people(&self, ctx: &Context<'_>) -> Result<Vec<Person<A>>> {
        require_location_access(ctx, &self.rec.id)?;
        let app = ctx.data_unchecked::<Arc<A>>();
        let items = app
            .db()
            .list_members_for_location(&self.rec.id, true)
            .await
            .map_err(|e| {
                warn!("db error: {:?}", e);
                e
            })?;

        Ok(items.into_iter().map(|p| Person::new(p)).collect())
    }
    async fn periods(
        &self,
        ctx: &Context<'_>,
        only_active: Option<bool>,
        start_time: Option<i64>,
        end_time: Option<i64>,
        categories: Option<Vec<ID>>,
        after: Option<String>,
        before: Option<String>,
        first: Option<i32>,
        last: Option<i32>,
    ) -> Result<Connection<String, Period<A>, EmptyFields, EmptyFields>> {
        let after_cursor = after.as_deref().map(decode_period_cursor).transpose()?;
        let before_cursor = before.as_deref().map(decode_period_cursor).transpose()?;
        let has_after = after_cursor.is_some();
        let has_before = before_cursor.is_some();
        let (page_size, is_last_mode) =
            pagination_args(first, last, DEFAULT_PERIOD_PAGE_SIZE, MAX_PERIOD_PAGE_SIZE)?;
        let fetch_limit = i32::try_from(page_size.saturating_add(1))
            .map_err(|_| anyhow!("Requested page is too large"))?;
        let category_ids: Option<Vec<String>> =
            categories.map(|cs| cs.into_iter().map(|c| c.0).collect());

        let range = match (start_time, end_time) {
            (None, None) => None,
            (Some(_), None) | (None, Some(_)) => {
                return Err(anyhow!("start_time and end_time must both be provided"));
            }
            (Some(start_time), Some(end_time)) => {
                if start_time >= end_time {
                    return Err(anyhow!("start_time must be before end_time"));
                }
                let range_start = u64::try_from(start_time)
                    .map_err(|_| anyhow!("start_time must be a non-negative unix timestamp"))?;
                let range_end = u64::try_from(end_time)
                    .map_err(|_| anyhow!("end_time must be a non-negative unix timestamp"))?;
                Some((range_start, range_end))
            }
        };

        require_location_access(ctx, &self.rec.id)?;
        let app = ctx.data_unchecked::<Arc<A>>();
        let items = app
            .db()
            .list_periods_for_location(
                &self.rec.id,
                only_active.unwrap_or(false),
                range,
                category_ids.as_deref(),
                db::ListPeriodsPage {
                    after: after_cursor,
                    before: before_cursor,
                    limit: fetch_limit,
                    descending: !is_last_mode,
                },
            )
            .await
            .map_err(|e| {
                warn!("db error: {:?}", e);
                e
            })?;

        Ok(build_connection(
            items,
            page_size,
            is_last_mode,
            has_after,
            has_before,
            |p| (encode_period_cursor(p), Period::new(p.clone())),
        ))
    }
    async fn period_summary_by_member(
        &self,
        ctx: &Context<'_>,
        start_time: i64,
        end_time: i64,
        categories: Option<Vec<ID>>,
    ) -> Result<Vec<MemberPeriodSummary<A>>> {
        self.load_period_summary_by_member(ctx, start_time, end_time, categories)
            .await
    }

    async fn period_summary_by_category(
        &self,
        ctx: &Context<'_>,
        start_time: i64,
        end_time: i64,
    ) -> Result<Vec<CategoryPeriodSummary<A>>> {
        self.load_period_summary_by_category(ctx, start_time, end_time)
            .await
    }

    async fn period_summary_by_member_by_category(
        &self,
        ctx: &Context<'_>,
        start_time: i64,
        end_time: i64,
    ) -> Result<Vec<MemberCategoryPeriodSummary<A>>> {
        self.load_period_summary_by_member_by_category(ctx, start_time, end_time)
            .await
    }

    async fn period_summary_by_category_by_member(
        &self,
        ctx: &Context<'_>,
        start_time: i64,
        end_time: i64,
    ) -> Result<Vec<CategoryMemberPeriodSummary<A>>> {
        self.load_period_summary_by_category_by_member(ctx, start_time, end_time)
            .await
    }

    async fn period_summary_by_day_by_category_by_member(
        &self,
        ctx: &Context<'_>,
        start_time: i64,
        end_time: i64,
    ) -> Result<Vec<DayCategoryPeriodSummary<A>>> {
        self.load_period_summary_by_day_by_category_by_member(ctx, start_time, end_time)
            .await
    }

    /// Per-day, per-member activity for this location, used to power the
    /// attendance heatmap. Unlike `period_summary_by_day_by_category_by_member`,
    /// this counts every period regardless of whether it has a category, and
    /// counts still-open periods towards `period_count` (though not
    /// `total_time`) so an in-progress check-in still shows up as activity
    /// for today. Days are returned in ascending order (the natural order for
    /// a left-to-right time series), unlike the descending order used by the
    /// other day-bucketed resolver.
    async fn period_summary_by_day_by_member(
        &self,
        ctx: &Context<'_>,
        start_time: i64,
        end_time: i64,
        categories: Option<Vec<ID>>,
    ) -> Result<Vec<DayMemberPeriodSummary<A>>> {
        self.load_period_summary_by_day_by_member(ctx, start_time, end_time, categories)
            .await
    }

    /// The enabled users with an Admin or Read only role at this unit, by email: the
    /// people who can be chosen to hear about its kiosks going offline. Super users
    /// without a role here are not listed. For the unit's Admins (and super users)
    /// only, since it shows everyone's email address.
    async fn users_with_access(&self, ctx: &Context<'_>) -> Result<Vec<LocationUser>> {
        require_unit_admin_user(ctx, &self.rec.id)?;
        let app = ctx.data_unchecked::<Arc<A>>();
        let mut users: Vec<LocationUser> = app
            .db()
            .list_users()
            .await?
            .into_iter()
            .filter(|u| crate::offline_alert::user_qualifies(u, &self.rec.id))
            .map(|u| LocationUser {
                role: if u.location_grants.contains(&self.rec.id) {
                    LocationUserRole::Admin
                } else {
                    LocationUserRole::ReadOnly
                },
                id: ID(u.id),
                email: u.email,
            })
            .collect();
        users.sort_by_key(|a| a.email.to_lowercase());
        Ok(users)
    }

    async fn sessions(&self, ctx: &Context<'_>) -> Result<Vec<Session<A>>> {
        require_location_access(ctx, &self.rec.id)?;
        let app = ctx.data_unchecked::<Arc<A>>();
        let items = app
            .db()
            .list_sessions(ListSessionsQuery::ByLocation(self.rec.id.to_string()))
            .await
            .map_err(|e| {
                warn!("db error: {:?}", e);
                e
            })?;

        Ok(items.into_iter().map(Session::new).collect())
    }
    async fn dashboard_summary(
        &self,
        ctx: &Context<'_>,
        as_of: Option<i64>,
    ) -> Result<LocationDashboardSummary> {
        self.load_dashboard_summary(ctx, as_of).await
    }

    /// The unit's perpetual trophies, in cabinet order, each with its holder if it has
    /// one. Every trophy is listed, held or not.
    async fn trophies(&self, ctx: &Context<'_>) -> Result<Vec<super::trophies::Trophy<A>>> {
        require_location_access(ctx, &self.rec.id)?;
        let app = ctx.data_unchecked::<Arc<A>>();
        super::trophies::location_trophies(app.as_ref(), &self.rec.id).await
    }
    async fn badge_leaderboard(
        &self,
        ctx: &Context<'_>,
        limit: Option<i32>,
    ) -> Result<Vec<LocationBadgeLeaderboardEntry<A>>> {
        self.load_badge_leaderboard(ctx, limit).await
    }
}

/// `QueryRoot`'s fields for this module.
pub struct LocationsQuery<A>(pub(super) PhantomData<A>);

#[Object]
impl<A: App + HasDb + Send + Sync + 'static> LocationsQuery<A> {
    #[graphql(guard = "AuthGuard::new(AuthRequirement::Authenticated)")]
    async fn location(
        &self,
        ctx: &Context<'_>,
        #[graphql(desc = "ID for the location to look up")] id: ID,
    ) -> Result<Location<A>> {
        if id.is_empty() {
            return Err(anyhow!("Location ID cannot be empty"));
        }
        require_location_access(ctx, &id)?;

        let loader = ctx.data_unchecked::<DataLoader<DatabaseLoader<A>>>();
        let rec = loader
            .load_one(LocationId(id.clone()))
            .await
            .map_err(|e| anyhow!("Failed to load location via DataLoader: {}", e))?
            .flatten()
            .ok_or_else(|| anyhow!("Location with ID {:?} missing", id))?;

        Ok(rec)
    }

    #[graphql(guard = "AuthGuard::new(AuthRequirement::SuperUser)")]
    async fn locations(&self, ctx: &Context<'_>) -> Result<Vec<Location<A>>> {
        let app = ctx.data_unchecked::<Arc<A>>();
        let items = app
            .db()
            .list_locations(crate::db::ListLocationsFilter::EnabledOnly)
            .await?;

        Ok(items.into_iter().map(|rec| Location::new_db(rec)).collect())
    }
}

/// `MutationRoot`'s fields for this module.
pub struct LocationsMutation<A> {
    pub(super) app: Arc<A>,
}

#[Object]
impl<A: App + HasDb + HasQueues + Send + Sync + 'static> LocationsMutation<A> {
    #[graphql(guard = "AuthGuard::new(AuthRequirement::SuperUser)")]
    async fn create_location(
        &self,
        name: String,
        nitc_enabled: Option<i64>,
    ) -> Result<Location<A>> {
        let nitc_enabled = nitc_enabled
            .and_then(|ts| u64::try_from(ts).ok())
            .filter(|&ts| ts > 0);
        let rec = self
            .app
            .db()
            .create_location(&name, nitc_enabled, None)
            .await?;

        Ok(Location::new_db(rec))
    }

    #[graphql(guard = "AuthGuard::new(AuthRequirement::SuperUser)")]
    async fn update_location(
        &self,
        id: ID,
        name: String,
        enabled: bool,
        nitc_enabled: Option<i64>,
        // Omitting nitc_complete_on_export leaves the location's current preference unchanged,
        // so a client that doesn't know about the field can't silently reset it.
        nitc_complete_on_export: Option<bool>,
        // Omitted for the same reason as nitc_complete_on_export above.
        gamification_enabled: Option<bool>,
        // Likewise.
        badge_emails_enabled: Option<bool>,
        // Likewise.
        sign_out_reminders_enabled: Option<bool>,
    ) -> Result<Location<A>> {
        let nitc_enabled = nitc_enabled
            .and_then(|ts| u64::try_from(ts).ok())
            .filter(|&ts| ts > 0);
        self.app
            .db()
            .update_location(
                &id,
                db::LocationUpdateShape::Fields {
                    name: &name,
                    enabled,
                    nitc_enabled,
                    nitc_complete_on_export,
                    gamification_enabled,
                    badge_emails_enabled,
                    sign_out_reminders_enabled,
                },
            )
            .await?;

        let rec = self.app.db().get_locations(&[&id]).await?;
        Ok(Location::new_db(
            rec.into_iter()
                .next()
                .flatten()
                .ok_or_else(|| anyhow!("Location with ID {:?} missing", id))?,
        ))
    }

    #[graphql(guard = "AuthGuard::new(AuthRequirement::User)")]
    async fn enqueue_member_sync(&self, ctx: &Context<'_>, location_id: ID) -> Result<bool> {
        require_writable(ctx)?;
        require_location_write_access(ctx, &location_id)?;
        self.app
            .db()
            .get_locations(&[&location_id])
            .await?
            .into_iter()
            .next()
            .flatten()
            .ok_or_else(|| anyhow!("Location {:?} not found", location_id))?;
        self.app
            .queues()
            .enqueue_location_sync(&location_id)
            .await?;
        Ok(true)
    }
}

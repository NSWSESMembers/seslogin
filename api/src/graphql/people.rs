//! Members.

use anyhow::{Result, anyhow};
use async_graphql::connection::{Connection, EmptyFields};
use async_graphql::dataloader::DataLoader;
use async_graphql::{Context, ID, Object, SimpleObject};
use std::collections::HashMap;
use std::marker::PhantomData;
use std::sync::Arc;
use tracing::warn;

use super::auth::{
    AuthGuard, AuthRequirement, can_write_location, require_location_access,
    require_location_write_access, require_person_access, require_writable,
};
use super::dataloader::DatabaseLoader;
use super::locations::Location;
use super::pagination::{build_connection, pagination_args};
use super::periods::{
    DEFAULT_PERIOD_PAGE_SIZE, MAX_PERIOD_PAGE_SIZE, Period, decode_period_cursor,
    encode_period_cursor,
};
use super::{LocationId, PersonId};
use crate::app::{App, HasDb};
use crate::badges;
use crate::db::{self, LocationStore, PeriodStore, PersonStore};

/// Names of the locations in `state`, for badges named after a unit. Goes through the
/// DataLoader because `badges` is resolved once per member of a list: a direct read here
/// is one DynamoDB call per member.
async fn location_name_by_id_for_badges<A: App + HasDb + Send + Sync + 'static>(
    ctx: &Context<'_>,
    state: &badges::BadgeState,
) -> Result<HashMap<String, String>> {
    let location_ids: Vec<LocationId> = state
        .locations
        .keys()
        .map(|id| LocationId(ID(id.clone())))
        .collect();
    if location_ids.is_empty() {
        return Ok(HashMap::new());
    }

    let loader = ctx.data_unchecked::<DataLoader<DatabaseLoader<A>>>();
    let locations = loader
        .load_many(location_ids)
        .await
        .map_err(|e| anyhow!("Failed to load locations via DataLoader: {}", e))?;
    Ok(locations
        .into_values()
        .flatten()
        .map(|location| (location.rec.id, location.rec.name))
        .collect())
}

#[derive(Debug, PartialEq)]
pub struct Person<A: App + HasDb + 'static> {
    _marker: std::marker::PhantomData<A>,
    pub(super) rec: db::Person,
}

impl<A: App + HasDb + Send + Sync> Person<A> {
    pub fn new(rec: db::Person) -> Self {
        Self {
            _marker: Default::default(),
            rec,
        }
    }
}

impl<A: App + HasDb + Send + Sync> Clone for Person<A> {
    fn clone(&self) -> Self {
        Self {
            _marker: Default::default(),
            rec: self.rec.clone(),
        }
    }
}

#[derive(SimpleObject, Clone, Debug)]
pub struct PersonBadge {
    /// Globally unique per (person, badge) pair; use `badge_id` for the badge type.
    pub id: String,
    pub badge_id: String,
    pub name: String,
    pub description: String,
    pub tier: String,
    pub icon: String,
    pub awarded_at: i64,
}

#[derive(SimpleObject, Clone, Debug)]
pub struct PersonBadgeProgress {
    /// Globally unique per (person, badge) pair; use `badge_id` for the badge type.
    pub id: String,
    pub badge_id: String,
    pub name: String,
    pub description: String,
    pub tier: String,
    pub icon: String,
    pub source: String,
    pub earned: bool,
    pub awarded_at: Option<i64>,
    /// Current progress toward `target`, when this badge's rule tracks a
    /// countable metric. Null when the badge has no meaningful running total
    /// (e.g. manual/nightly-awarded and fixed-date badges) — the client
    /// should show a plain locked/earned state instead of a progress bar.
    pub current: Option<i64>,
    pub target: Option<i64>,
}

/// A directory entity (unit, cluster, team, section, ...) a member is assigned to.
#[derive(SimpleObject, Clone, Debug)]
pub struct PersonUnitAssignment {
    pub entity_id: String,
    pub entity_name: Option<String>,
    pub entity_code: Option<String>,
    /// The location this entity is, when it is one of ours.
    pub location_id: Option<ID>,
    /// Whether this is the member's primary location.
    pub is_primary: bool,
    pub updated_at: Option<i64>,
}

#[Object]
impl<A: App + HasDb + Send + Sync> Person<A> {
    async fn id(&self) -> ID {
        async_graphql::ID(self.rec.id.clone())
    }

    /// this will be "" if missing
    async fn first_name(&self) -> &String {
        &self.rec.first_name
    }

    /// this will be "" if missing
    async fn last_name(&self) -> &String {
        &self.rec.last_name
    }

    /// this can be null
    async fn registration_number(&self) -> &Option<String> {
        &self.rec.registration_number
    }
    /// for backwards compatibility
    async fn member_number(&self) -> &Option<String> {
        &self.rec.registration_number
    }

    /// this can be null
    async fn ses_api_person_id(&self) -> &Option<String> {
        &self.rec.ses_api_person_id
    }

    /// this can be null
    async fn email(&self) -> &Option<String> {
        &self.rec.email
    }

    // The fields below are personal contact details, so each one is limited to users and
    // API tokens with access to any of the member's units (primary or secondary).
    // This deliberately narrows the rule that `Person`'s own fields are unchecked (that
    // exists so a kiosk can show a visiting member from another unit): a kiosk never
    // needs these, so sessions are refused outright.

    /// The SES directory's preferred name. Users and API tokens with access to any of
    /// the member's units only; never a kiosk.
    #[graphql(guard = "AuthGuard::new(AuthRequirement::UserOrApiToken)")]
    async fn preferred_name(&self, ctx: &Context<'_>) -> Result<Option<String>> {
        require_person_access(ctx, &self.rec)?;
        Ok(self.rec.preferred_name.clone())
    }

    /// The SES directory entities the member is assigned to, primary first and then by
    /// name. Same access as `preferredName`.
    #[graphql(guard = "AuthGuard::new(AuthRequirement::UserOrApiToken)")]
    async fn units(&self, ctx: &Context<'_>) -> Result<Vec<PersonUnitAssignment>> {
        require_person_access(ctx, &self.rec)?;
        let app = ctx.data_unchecked::<Arc<A>>();
        let mut units = app
            .db()
            .list_person_units(&self.rec.id)
            .await
            .map_err(|e| {
                warn!("db error: {:?}", e);
                e
            })?;
        units.sort_by(|a, b| {
            b.is_primary
                .cmp(&a.is_primary)
                .then_with(|| {
                    a.entity_name
                        .as_deref()
                        .unwrap_or_default()
                        .to_lowercase()
                        .cmp(&b.entity_name.as_deref().unwrap_or_default().to_lowercase())
                })
                .then_with(|| a.entity_id.cmp(&b.entity_id))
        });
        Ok(units
            .into_iter()
            .map(|u| PersonUnitAssignment {
                entity_id: u.entity_id,
                entity_name: u.entity_name,
                entity_code: u.entity_code,
                location_id: u.location_id.map(ID),
                is_primary: u.is_primary,
                updated_at: u.updated_at.map(|t| t as i64),
            })
            .collect())
    }

    async fn deleted(&self) -> bool {
        self.rec.deleted.is_some()
    }

    /// Set when member sync has observed this person missing from their location's SES
    /// payload. They are soft-deleted once the marker ages past the grace window, unless
    /// a later sync sees them again and clears it.
    async fn missing_since(&self) -> Option<i64> {
        self.rec.missing_since.map(|t| t as i64)
    }

    async fn created_at(&self) -> Option<i64> {
        self.rec.created_at.map(|t| t as i64)
    }

    async fn updated_at(&self) -> Option<i64> {
        self.rec.updated_at.map(|t| t as i64)
    }

    /// The member's primary unit: the one that owns the record, and the only one whose
    /// admins may edit or delete it. A member who also volunteers at other units is
    /// listed there too (`isMemberOf`), but `locationId` stays this one.
    async fn location_id(&self) -> ID {
        ID(self.rec.location_id.clone())
    }

    /// Whether this person is a member of the given unit: their primary unit, or one they
    /// hold a Volunteer assignment at. Says nothing about who may edit them: that is
    /// `viewerCanEdit`.
    async fn is_member_of(&self, location_id: ID) -> bool {
        self.rec.is_member_of(&location_id)
    }

    /// Whether the current caller may edit or delete this person. This is write access
    /// at the member's PRIMARY unit, matching `updatePerson` and `deletePerson`: a secondary
    /// unit's admins can see the member but not change the record. False for Read only
    /// users, kiosks and edit links.
    async fn viewer_can_edit(&self, ctx: &Context<'_>) -> bool {
        can_write_location(ctx, &self.rec.location_id)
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

    /// Earned badges for this person across all locations.
    ///
    /// `location_id` is used only for access control.
    async fn badges(&self, ctx: &Context<'_>, location_id: ID) -> Result<Vec<PersonBadge>> {
        require_location_access(ctx, &location_id)?;
        let Some(state) = badges::read_state(&self.rec.id, self.rec.badge_state.as_deref()) else {
            return Ok(vec![]);
        };
        let location_name_by_id = location_name_by_id_for_badges::<A>(ctx, &state).await?;
        let awards = badges::awards_all_locations(&state);
        Ok(awards
            .into_iter()
            .map(|a| {
                let badge_id = a.badge.id.clone();
                let (name, description) = if let Some(dynamic_location_id) =
                    badges::first_signin_badge_location_id(&badge_id)
                {
                    if let Some(location_name) = location_name_by_id.get(dynamic_location_id) {
                        (location_name.clone(), format!("Visited {}", location_name))
                    } else {
                        (a.badge.name, a.badge.description)
                    }
                } else {
                    (a.badge.name, a.badge.description)
                };

                PersonBadge {
                    id: format!("PersonBadge:{}:{}", self.rec.id, badge_id),
                    badge_id,
                    name,
                    description,
                    tier: a.badge.tier,
                    icon: a.badge.icon,
                    awarded_at: a.awarded_at as i64,
                }
            })
            .collect())
    }

    /// Full badge catalog with earned status for this person across all
    /// locations.
    ///
    /// `location_id` is used only for access control.
    async fn badge_progress(
        &self,
        ctx: &Context<'_>,
        location_id: ID,
    ) -> Result<Vec<PersonBadgeProgress>> {
        require_location_access(ctx, &location_id)?;
        // Not the progress of a fresh state, which would claim nothing has been earned.
        let Some(state) = badges::read_state(&self.rec.id, self.rec.badge_state.as_deref()) else {
            return Ok(vec![]);
        };
        let location_name_by_id = location_name_by_id_for_badges::<A>(ctx, &state).await?;
        Ok(badges::progress_all_locations(&state)
            .into_iter()
            .map(|progress| {
                let badge_id = progress.badge.id.clone();
                let (name, description) = if let Some(dynamic_location_id) =
                    badges::first_signin_badge_location_id(&badge_id)
                {
                    if let Some(location_name) = location_name_by_id.get(dynamic_location_id) {
                        (location_name.clone(), format!("Visited {}", location_name))
                    } else {
                        (progress.badge.name, progress.badge.description)
                    }
                } else {
                    (progress.badge.name, progress.badge.description)
                };

                PersonBadgeProgress {
                    id: format!("PersonBadgeProgress:{}:{}", self.rec.id, badge_id),
                    badge_id,
                    name,
                    description,
                    tier: progress.badge.tier,
                    icon: progress.badge.icon,
                    source: progress.source,
                    earned: progress.earned,
                    awarded_at: progress.awarded_at.map(|t| t as i64),
                    current: progress.current.map(|c| c as i64),
                    target: progress.target.map(|t| t as i64),
                }
            })
            .collect())
    }

    async fn periods<'ctx>(
        &self,
        ctx: &Context<'ctx>,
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

        require_person_access(ctx, &self.rec)?;
        let app = ctx.data_unchecked::<Arc<A>>();
        let items = app
            .db()
            .list_periods_for_person(
                &self.rec.id,
                None,
                None,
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

    /// The person's most recent period (by start time), or null if they have none.
    async fn last_period(&self, ctx: &Context<'_>) -> Result<Option<Period<A>>> {
        require_person_access(ctx, &self.rec)?;
        let app = ctx.data_unchecked::<Arc<A>>();
        let mut items = app
            .db()
            .list_periods_for_person(
                &self.rec.id,
                None,
                None,
                None,
                db::ListPeriodsPage {
                    after: None,
                    before: None,
                    limit: 1,
                    descending: true,
                },
            )
            .await
            .map_err(|e| {
                warn!("db error: {:?}", e);
                e
            })?;
        Ok(items.drain(..).next().map(Period::new))
    }
}

/// Lightweight result of looking a person up by registration number. Carries only
/// the values the GSI query already returns, so no additional record fetch is needed.
#[derive(SimpleObject)]
pub struct PersonRef {
    /// The matched person's ID.
    id: ID,
    /// The registration/member number that was looked up.
    member_number: String,
}

/// `QueryRoot`'s fields for this module.
pub struct PeopleQuery<A>(pub(super) PhantomData<A>);

#[Object]
impl<A: App + HasDb + Send + Sync + 'static> PeopleQuery<A> {
    #[graphql(guard = "AuthGuard::new(AuthRequirement::Authenticated)")]
    async fn person(
        &self,
        ctx: &Context<'_>,
        #[graphql(desc = "ID for the person to look up")] id: ID,
    ) -> Result<Person<A>> {
        if id.is_empty() {
            return Err(anyhow!("Person ID cannot be empty"));
        }

        let loader = ctx.data_unchecked::<DataLoader<DatabaseLoader<A>>>();
        let rec = loader
            .load_one(PersonId(id.clone()))
            .await
            .map_err(|e| anyhow!("Failed to load person via DataLoader: {}", e))?
            .flatten()
            .ok_or_else(|| anyhow!("Person with ID {:?} missing", id))?;
        // Checked against any of the member's units (primary or secondary). A member
        // visiting an unrelated unit is still visible there through `Period.person`,
        // which is how kiosks and that unit's admins reach them; this lookup by id is not.
        require_person_access(ctx, &rec.rec)?;

        Ok(rec)
    }

    /// The person with this member number, or null if there is none *or* the caller
    /// cannot read any of the member's units (primary or secondary), so it cannot be used to probe for member
    /// numbers at other units. Kiosk sign-in doesn't use this: `scanRegister2` looks the
    /// number up itself, which is what lets members sign in away from their own unit.
    #[graphql(guard = "AuthGuard::new(AuthRequirement::Authenticated)")]
    async fn person_by_registration_number(
        &self,
        ctx: &Context<'_>,
        #[graphql(name = "memberNumber", desc = "Registration/member number to look up")]
        registration_number: String,
    ) -> Result<Option<PersonRef>> {
        let registration_number = registration_number.trim();
        if registration_number.is_empty() {
            return Err(anyhow!("registration_number cannot be empty"));
        }

        let app = ctx.data_unchecked::<Arc<A>>().clone();
        let matches = app
            .db()
            .get_person_id_by_registration_number(registration_number)
            .await?;
        let Some(person_id) = db::at_most_one(matches, || {
            format!("Multiple people share registration number {registration_number}")
        })?
        else {
            return Ok(None);
        };
        let Some(person) = app.db().get_persons(&[&person_id]).await?.pop().flatten() else {
            return Ok(None);
        };
        if require_person_access(ctx, &person).is_err() {
            return Ok(None);
        }

        Ok(Some(PersonRef {
            id: ID(person_id),
            member_number: registration_number.to_string(),
        }))
    }
}

/// `MutationRoot`'s fields for this module.
pub struct PeopleMutation<A> {
    pub(super) app: Arc<A>,
}

impl<A: App + HasDb + Send + Sync + 'static> PeopleMutation<A> {
    /// Reject the mutation if any non-deleted person already holds `registration_number`.
    ///
    /// Registration numbers (member numbers) are intended to be globally unique. DynamoDB cannot
    /// enforce uniqueness on a non-key attribute, so we check at the application layer before
    /// writing. Soft-deleted holders do not block reuse — only active duplicates are the problem.
    ///
    /// `exclude_person_id` is the id of the record being edited, so that re-saving a person with
    /// its own unchanged number succeeds.
    async fn ensure_registration_number_available(
        &self,
        registration_number: &str,
        exclude_person_id: Option<&str>,
    ) -> Result<()> {
        let candidate_ids: Vec<String> = self
            .app
            .db()
            .get_person_id_by_registration_number(registration_number)
            .await?
            .into_iter()
            .filter(|id| Some(id.as_str()) != exclude_person_id)
            .collect();

        if candidate_ids.is_empty() {
            return Ok(());
        }

        let has_active_holder = self
            .app
            .db()
            .get_persons(&candidate_ids)
            .await?
            .into_iter()
            .flatten()
            .any(|person| person.deleted.is_none());

        if has_active_holder {
            return Err(anyhow!(
                "A member with member number {registration_number} already exists"
            ));
        }

        Ok(())
    }
}

#[Object]
impl<A: App + HasDb + Send + Sync + 'static> PeopleMutation<A> {
    #[graphql(guard = "AuthGuard::new(AuthRequirement::User)")]
    async fn create_person(
        &self,
        ctx: &Context<'_>,
        location_id: ID,
        first_name: String,
        last_name: String,
        #[graphql(name = "memberNumber")] registration_number: String,
    ) -> Result<Person<A>> {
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

        self.ensure_registration_number_available(&registration_number, None)
            .await?;

        let rec = self
            .app
            .db()
            .create_person(&location_id, &first_name, &last_name, &registration_number)
            .await?;

        Ok(Person::new(rec))
    }

    #[graphql(guard = "AuthGuard::new(AuthRequirement::User)")]
    async fn update_person(
        &self,
        ctx: &Context<'_>,
        id: ID,
        first_name: String,
        last_name: String,
        #[graphql(name = "memberNumber")] registration_number: String,
    ) -> Result<Person<A>> {
        require_writable(ctx)?;
        let existing = self
            .app
            .db()
            .get_persons(&[&id])
            .await?
            .into_iter()
            .next()
            .flatten()
            .ok_or_else(|| anyhow!("Person with ID {:?} missing", id))?;
        require_location_write_access(ctx, &existing.location_id)?;

        self.ensure_registration_number_available(&registration_number, Some(id.as_str()))
            .await?;

        self.app
            .db()
            .update_person(
                &id,
                db::PersonUpdateShape::Fields {
                    first_name: &first_name,
                    last_name: &last_name,
                    registration_number: &registration_number,
                },
            )
            .await?;

        let mut rec = self.app.db().get_persons(&[&id]).await?;
        Ok(Person::new(rec.pop().flatten().ok_or_else(|| {
            anyhow!("Person with ID {:?} missing", id)
        })?))
    }

    #[graphql(guard = "AuthGuard::new(AuthRequirement::User)")]
    async fn delete_person(&self, ctx: &Context<'_>, id: ID) -> Result<bool> {
        require_writable(ctx)?;
        let existing = self
            .app
            .db()
            .get_persons(&[&id])
            .await?
            .into_iter()
            .next()
            .flatten()
            .ok_or_else(|| anyhow!("Person with ID {:?} missing", id))?;
        require_location_write_access(ctx, &existing.location_id)?;

        self.app
            .db()
            .update_person(&id, db::PersonUpdateShape::Delete)
            .await?;
        Ok(true)
    }
}

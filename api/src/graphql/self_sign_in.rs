//! Self sign-in: a member signed in to Tally signs themselves in and out at a unit,
//! exactly as they would by typing their member number at a kiosk there. The unit is
//! their primary unit unless they pick another they can use in Tally (see
//! [`sign_in_location_id`]), as a member may sign in at another unit's kiosk.
//!
//! The authority is being that member (an [`AuthInfo::Member`]), **not** a location
//! grant: a member needs no role anywhere to sign themselves in at their primary unit. So this
//! deliberately uses neither `require_location_access` nor
//! `require_location_write_access`; [`linked_person`] is the check, plus
//! `require_member_location` for a unit other than their primary unit. Only Tally members qualify —
//! users on their own, kiosk sessions, API tokens and period links are refused — and
//! only the chosen unit's periods are ever considered, as at a kiosk, which scopes by
//! location. `selfSignIn` / `selfSignOut` are in [`SelfSignInMutation`].

use anyhow::{Result, anyhow};
use async_graphql::{Context, ID, Object, SimpleObject};
use std::collections::HashMap;
use std::marker::PhantomData;
use std::sync::Arc;
use tracing::warn;

use super::auth::{require_member_location, require_writable};
use super::error::{ApiError, ErrorCode};
use super::events::{
    enqueue_nitc_export, note_signed_in, note_signed_out, publish_period_closed,
    publish_period_opened,
};
use super::locations::Location;
use super::people::Person;
use super::periods::Period;
use super::quick_pick::{QuickPick, build_quick_pick};
use crate::app::{App, HasDb, HasQueues, HasRealtime};
use crate::auth::AuthInfo;
use crate::db::{self, CategoryStore, Handler, LocationStore, PeriodStore, PersonStore};

/// Why a mutation could not find the caller's member.
const NO_MEMBER: &str = "Your member record is no longer available";

/// The person ID of the member signed in to Tally, refusing every other kind of caller.
/// A user on their own, a kiosk, an API token and an edit link are FORBIDDEN (they are
/// not a member acting for themselves).
pub(super) fn require_member_id(ctx: &Context<'_>) -> Result<String> {
    match ctx.data_opt::<AuthInfo>() {
        Some(AuthInfo::Member { person_id, .. }) => Ok(person_id.clone()),
        Some(_) => Err(ApiError::forbidden(
            "Only a member signed in to Tally can sign themselves in or out",
        )
        .into()),
        None => Err(ApiError::new(
            super::error::ErrorCode::Unauthenticated,
            "Must be authenticated",
        )
        .into()),
    }
}

/// The caller's member, read fresh: `None` when they have since been deleted.
pub(super) async fn linked_person<A: App + HasDb + Send + Sync + 'static>(
    ctx: &Context<'_>,
    app: &A,
) -> Result<Option<db::Person>> {
    let person_id = require_member_id(ctx)?;
    Ok(app
        .db()
        .get_persons(&[&person_id])
        .await?
        .into_iter()
        .next()
        .flatten()
        .filter(|p| p.deleted.is_none()))
}

/// [`linked_person`] for a mutation, where "none" is an error rather than a null.
pub(super) async fn require_linked_person<A: App + HasDb + Send + Sync + 'static>(
    ctx: &Context<'_>,
    app: &A,
) -> Result<db::Person> {
    linked_person(ctx, app)
        .await?
        .ok_or_else(|| ApiError::bad_request(NO_MEMBER).into())
}

/// The unit to sign `person` in at: `location_id` when given, which must be a unit the
/// member may use in Tally (any unit they belong to, or one the user signed in alongside
/// them holds either role at; see [`require_member_location`]), else their primary unit.
pub(super) fn sign_in_location_id(
    ctx: &Context<'_>,
    person: &db::Person,
    location_id: Option<&str>,
) -> Result<String> {
    match location_id {
        Some(id) => {
            require_member_location(ctx, id, "Only a member signed in to Tally can sign in")?;
            Ok(id.to_string())
        }
        None => Ok(person.location_id.clone()),
    }
}

/// The member's newest open period at `location_id`, as `scanRegister2` looks it up
/// at that unit's kiosk. A period open at any other unit is ignored.
pub(super) async fn open_period_at(
    db: &impl Handler,
    person: &db::Person,
    location_id: &str,
) -> Result<Option<db::Period>> {
    Ok(db
        .list_periods_for_person(
            &person.id,
            Some(location_id),
            Some(true),
            None,
            db::ListPeriodsPage {
                after: None,
                before: None,
                limit: 10,
                descending: true,
            },
        )
        .await?
        .into_iter()
        .find(|p| p.deleted.is_none() && p.end_time.is_none()))
}

/// The most open sign-ins a unit's who's-here list returns. The kiosk's list is far
/// shorter in practice; this only bounds a pathological unit.
const WHOS_HERE_LIMIT: i32 = 500;

/// One open sign-in at the unit, as the kiosk's Who's here list shows it. Deliberately
/// narrow: no guest reason, member number or other period fields.
#[derive(SimpleObject)]
pub struct WhosHereEntry {
    /// The period id.
    id: ID,
    /// "First Last" for a member, the guest's name for a guest ("Guest" if blank).
    name: String,
    guest: bool,
    /// Unix seconds.
    start_time: u64,
    /// This is the calling member's own period.
    is_me: bool,
}

/// Everyone signed in at `location_id`, oldest sign-in first, marking `person`'s own
/// periods. The location is one [`sign_in_location_id`] allowed.
async fn whos_here(
    db: &impl Handler,
    location_id: &str,
    person: &db::Person,
) -> Result<Vec<WhosHereEntry>> {
    let mut periods: Vec<db::Period> = db
        .list_periods_for_location(
            location_id,
            true,
            None,
            None,
            db::ListPeriodsPage {
                after: None,
                before: None,
                limit: WHOS_HERE_LIMIT,
                descending: false,
            },
        )
        .await?
        .into_iter()
        .filter(|p| p.deleted.is_none() && p.end_time.is_none())
        .collect();
    periods.sort_by(|a, b| {
        a.start_time
            .cmp(&b.start_time)
            .then_with(|| a.id.cmp(&b.id))
    });

    let mut ids: Vec<&str> = periods
        .iter()
        .filter(|p| p.guest_name.is_none())
        .filter_map(|p| p.person_id.as_deref())
        .collect();
    ids.sort_unstable();
    ids.dedup();
    let names: HashMap<String, String> = if ids.is_empty() {
        HashMap::new()
    } else {
        db.get_persons(&ids)
            .await?
            .into_iter()
            .flatten()
            .filter(|p| p.deleted.is_none())
            .map(|p| (p.id, format!("{} {}", p.first_name, p.last_name)))
            .collect()
    };

    Ok(periods
        .into_iter()
        .map(|p| {
            let guest = p.guest_name.is_some();
            let name = match (&p.guest_name, &p.person_id) {
                (Some(g), _) if g.trim().is_empty() => "Guest".to_string(),
                (Some(g), _) => g.clone(),
                (None, Some(id)) => names
                    .get(id)
                    .cloned()
                    .unwrap_or_else(|| "Unknown member".to_string()),
                (None, None) => "Unknown member".to_string(),
            };
            WhosHereEntry {
                is_me: p.person_id.as_deref() == Some(person.id.as_str()),
                id: ID(p.id),
                name,
                guest,
                start_time: p.start_time,
            }
        })
        .collect())
}

/// A member's own sign-in state at one unit.
pub struct SelfSignInStatus<A: App + HasDb + 'static> {
    _marker: std::marker::PhantomData<A>,
    pub(super) person: db::Person,
    pub(super) location: db::Location,
    pub(super) open_period: Option<db::Period>,
}

/// A member's own sign-in state at one unit: their primary unit, or the one asked for.
#[Object]
impl<A: App + HasDb + Send + Sync + 'static> SelfSignInStatus<A> {
    /// The member.
    async fn person(&self) -> Person<A> {
        Person::new(self.person.clone())
    }

    /// The unit this status is for, where `selfSignIn` with the same `locationId`
    /// signs in: the member's primary unit unless another was asked for.
    async fn location(&self) -> Location<A> {
        Location::new_db(self.location.clone())
    }

    /// The member's newest open period at this unit; null when signed out here. A
    /// period open at another unit is not shown.
    async fn open_period(&self) -> Option<Period<A>> {
        self.open_period.clone().map(Period::new)
    }

    /// The same sign-out shortcuts a kiosk gets. Only computed when selected; null
    /// if they could not be built.
    async fn quick_pick(&self, ctx: &Context<'_>) -> Option<QuickPick<A>> {
        let app = ctx.data_unchecked::<Arc<A>>();
        match build_quick_pick(app.as_ref(), &self.location.id, &self.person.id).await {
            Ok(qp) => Some(qp),
            Err(e) => {
                warn!(
                    "failed to build quick pick for person {}: {e:?}",
                    self.person.id
                );
                None
            }
        }
    }

    /// Everyone currently signed in at this unit (open, not deleted periods, members
    /// and guests), oldest sign-in first. Computed only when selected.
    async fn whos_here(&self, ctx: &Context<'_>) -> Result<Vec<WhosHereEntry>> {
        let app = ctx.data_unchecked::<Arc<A>>();
        whos_here(app.db(), &self.location.id, &self.person).await
    }
}

/// Body of `Query.selfSignInStatus`.
pub(super) async fn status<A: App + HasDb + Send + Sync + 'static>(
    ctx: &Context<'_>,
    app: &A,
    location_id: Option<&str>,
) -> Result<Option<SelfSignInStatus<A>>> {
    let Some(person) = linked_person(ctx, app).await? else {
        return Ok(None);
    };
    let location_id = sign_in_location_id(ctx, &person, location_id)?;
    let location = app
        .db()
        .get_locations(&[&location_id])
        .await?
        .into_iter()
        .next()
        .flatten()
        .ok_or_else(|| -> anyhow::Error {
            if location_id == person.location_id {
                anyhow!("Location with ID {location_id} missing")
            } else {
                ApiError::not_found("Location", &location_id).into()
            }
        })?;
    let open_period = open_period_at(app.db(), &person, &location.id).await?;
    Ok(Some(SelfSignInStatus {
        _marker: Default::default(),
        person,
        location,
        open_period,
    }))
}

/// `QueryRoot`'s fields for this module.
pub struct SelfSignInQuery<A>(pub(super) PhantomData<A>);

#[Object]
impl<A: App + HasDb + Send + Sync + 'static> SelfSignInQuery<A> {
    /// The signed-in member's own sign-in state at a unit, for the Tally app: their primary
    /// unit, or `locationId` when given, which must be a unit they can use in Tally
    /// (`FORBIDDEN` otherwise). Null when the member has since been deleted. Tally
    /// members only. No location grant is needed at their primary unit — being the member is the
    /// authority (see `graphql::self_sign_in`).
    async fn self_sign_in_status(
        &self,
        ctx: &Context<'_>,
        location_id: Option<ID>,
    ) -> Result<Option<SelfSignInStatus<A>>> {
        let app = ctx.data_unchecked::<Arc<A>>();
        status(
            ctx,
            app.as_ref(),
            location_id.as_ref().map(|id| id.as_str()),
        )
        .await
    }
}

/// How far past the server's clock a self sign-out's end time may be: a little slack
/// for a phone whose clock runs ahead, no more.
const SELF_SIGN_OUT_FUTURE_SLACK_SECS: i64 = 60;

/// `MutationRoot`'s fields for this module.
pub struct SelfSignInMutation<A> {
    pub(super) app: Arc<A>,
}

#[Object]
impl<A: App + HasDb + HasQueues + HasRealtime + Send + Sync + 'static> SelfSignInMutation<A> {
    /// Sign the member signed in to Tally in at a unit, as typing their member number at
    /// a kiosk there would: their primary unit, or `locationId` when given, which must be a
    /// unit they can use in Tally (`FORBIDDEN` otherwise; any unit they belong to
    /// qualifies). Idempotent: if the member is
    /// already signed in at that unit, that period is returned unchanged, so a double tap
    /// never opens two. A period open at another unit is ignored. Tally members only,
    /// and no location grant is needed at any unit they belong to (being the member is the authority).
    async fn self_sign_in(&self, ctx: &Context<'_>, location_id: Option<ID>) -> Result<Period<A>> {
        require_writable(ctx)?;
        let person = require_linked_person(ctx, self.app.as_ref()).await?;
        let location_id =
            sign_in_location_id(ctx, &person, location_id.as_ref().map(|id| id.as_str()))?;
        if let Some(open) = open_period_at(self.app.db(), &person, &location_id).await? {
            return Ok(Period::new(open));
        }
        if location_id != person.location_id {
            // The primary unit always exists; any other may have gone.
            self.app
                .db()
                .get_locations(&[&location_id])
                .await?
                .into_iter()
                .next()
                .flatten()
                .ok_or_else(|| ApiError::not_found("Location", &location_id))?;
        }
        let rec = self
            .app
            .db()
            .start_period_for_person_location(&person.id, &location_id, None, None)
            .await?;
        note_signed_in(ctx, &rec);
        publish_period_opened(self.app.as_ref(), ctx, &location_id, &rec).await;
        Ok(Period::new(rec))
    }

    /// Sign the member out of one of their own open periods, at whichever unit, as
    /// `scanSignOut` does at a kiosk. `expectedVersion` is the period's `version` as
    /// the app last saw it; if it, or the sign-in, has changed since (e.g. a kiosk
    /// signed them out first) the write is refused with `CONFLICT` and nothing changes.
    /// The end cannot be more than a minute in the future, and the category must exist
    /// and be enabled. Times are Unix seconds.
    async fn self_sign_out(
        &self,
        ctx: &Context<'_>,
        id: ID,
        expected_version: i32,
        start_time: i64,
        end_time: i64,
        category_id: ID,
    ) -> Result<Period<A>> {
        require_writable(ctx)?;
        let person = require_linked_person(ctx, self.app.as_ref()).await?;

        // Surfaced to the member in the app, so the messages are written to be read.
        let mut rec = self
            .app
            .db()
            .get_periods(&[&id])
            .await?
            .into_iter()
            .next()
            .flatten()
            .filter(|p| p.deleted.is_none())
            .ok_or_else(|| ApiError::new(ErrorCode::NotFound, "That sign-in no longer exists"))?;
        if rec.guest_name.is_some() || rec.person_id.is_none() {
            return Err(ApiError::bad_request("Not a member sign-in").into());
        }
        if rec.person_id.as_deref() != Some(person.id.as_str()) {
            return Err(ApiError::forbidden("You can only sign yourself out").into());
        }
        if rec.end_time.is_some() {
            return Err(ApiError::new(ErrorCode::Conflict, "Already signed out").into());
        }
        let stale = || {
            ApiError::new(
                ErrorCode::Conflict,
                "This sign-in was changed elsewhere; refresh and try again",
            )
        };
        if u64::try_from(expected_version).ok() != Some(rec.version) {
            return Err(stale().into());
        }
        if start_time < 0 || start_time >= end_time {
            return Err(ApiError::bad_request("Start time must be before end time").into());
        }
        if end_time
            > (crate::clock::now_sec() as i64).saturating_add(SELF_SIGN_OUT_FUTURE_SLACK_SECS)
        {
            return Err(ApiError::bad_request("End time can't be in the future").into());
        }
        self.app
            .db()
            .get_categories(&[&category_id])
            .await?
            .into_iter()
            .next()
            .flatten()
            .filter(|c| c.enabled)
            .ok_or_else(|| ApiError::bad_request("That activity isn't available"))?;

        let new_version = self
            .app
            .db()
            .update_period(
                &rec.id,
                db::PeriodUpdateShape::TimeCategory {
                    start_time,
                    end_time,
                    category_id: &category_id,
                    // Not a kiosk, so there is no session to record.
                    signed_out_session_id: None,
                    comment: None,
                    // Lose cleanly to a kiosk sign-out or an admin edit that raced us.
                    expected_version: Some(rec.version),
                },
            )
            .await
            .map_err(|e| match e {
                db::Error::Conflict(_) => anyhow::Error::from(stale()),
                db::Error::NotFound(_) => {
                    ApiError::new(ErrorCode::NotFound, "That sign-in no longer exists").into()
                }
                e => e.into(),
            })?;
        note_signed_out(ctx, &rec);
        let old_nitc_event_id = rec.nitc_event_id.clone();
        rec.start_time = start_time as u64;
        rec.end_time = Some(end_time as u64);
        rec.category_id = Some(category_id.to_string());
        rec.version = new_version;

        enqueue_nitc_export(self.app.as_ref(), &rec.id, old_nitc_event_id.as_deref()).await?;
        publish_period_closed(self.app.as_ref(), ctx, &rec.location_id, &rec, false).await;
        Ok(Period::new(rec))
    }
}

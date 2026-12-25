//! Attendance periods.

#![allow(clippy::too_many_arguments)]

use anyhow::{Result, anyhow};
use async_graphql::dataloader::DataLoader;
use async_graphql::{Context, Enum, ID, MaybeUndefined, Object};
use std::marker::PhantomData;
use std::sync::Arc;
use tracing::{info, warn};

use super::auth::{
    AuthGuard, AuthRequirement, require_location_access, require_location_write_access,
    require_period_write_access, require_writable,
};
use super::categories::Category;
use super::dataloader::DatabaseLoader;
use super::error::ApiError;
use super::events::{enqueue_nitc_export, note_signed_out, publish_period_closed};
use super::kiosk_badges::apply_badge_events_for_period;
use super::locations::Location;
use super::people::Person;
use super::sessions::Session;
use super::{CategoryId, LocationId, NitcEventId, PersonId, SessionId};
use crate::app::{App, HasDb, HasMail, HasQueues, HasRealtime};
use crate::auth::AuthInfo;
use crate::db::{self, CategoryStore, LocationStore, PeriodStore, PersonStore};
use crate::mail::Handler as _;

#[derive(Debug, PartialEq)]
pub struct Period<A: App + HasDb + 'static> {
    _marker: std::marker::PhantomData<A>,
    pub(super) rec: db::Period,
}

impl<A: App + HasDb + Send + Sync> Period<A> {
    pub(crate) fn new(rec: db::Period) -> Self {
        Self {
            _marker: Default::default(),
            rec,
        }
    }
}

/// Load a session by its optional id via the DataLoader. Returns `None` when no
/// session id was recorded on the period (e.g. older periods, or admin-created
/// or admin-edited periods that have no kiosk session). Deleted sessions are
/// soft-deleted and still resolve, so a recorded id normally hydrates fine; the
/// final `flatten()` is just defensive against a genuinely missing row.
async fn load_optional_session<A: App + HasDb + Send + Sync + 'static>(
    ctx: &Context<'_>,
    session_id: &Option<String>,
) -> Result<Option<Session<A>>> {
    let Some(session_id) = session_id else {
        return Ok(None);
    };
    let loader = ctx.data_unchecked::<DataLoader<DatabaseLoader<A>>>();
    Ok(loader
        .load_one(SessionId(ID(session_id.clone())))
        .await
        .map_err(|e| anyhow!("Failed to load session via DataLoader: {}", e))?
        .flatten())
}

#[Object]
impl<A: App + HasDb + Send + Sync> Period<A> {
    async fn id(&self) -> ID {
        ID(self.rec.id.clone())
    }

    async fn person_id(&self) -> Option<ID> {
        self.rec.person_id.clone().map(ID)
    }

    async fn person(&self, ctx: &Context<'_>) -> Result<Option<Person<A>>> {
        let Some(person_id) = self.rec.person_id.clone() else {
            return Ok(None);
        };
        let loader = ctx.data_unchecked::<DataLoader<DatabaseLoader<A>>>();
        loader
            .load_one(PersonId(ID(person_id.clone())))
            .await
            .map_err(|e| anyhow!("Failed to load person via DataLoader: {}", e))?
            .flatten()
            .ok_or_else(|| anyhow!("Person with ID {} missing", person_id))
            .map(Some)
    }

    async fn guest_name(&self) -> Option<String> {
        self.rec.guest_name.clone()
    }

    async fn comment(&self) -> Option<String> {
        self.rec.comment.clone()
    }

    async fn location_id(&self) -> ID {
        ID(self.rec.location_id.clone())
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

    async fn category_id(&self) -> Option<ID> {
        self.rec.category_id.clone().map(ID)
    }

    async fn category(&self, ctx: &Context<'_>) -> Result<Option<Category<A>>> {
        Ok(match &self.rec.category_id {
            None => None,
            Some(category_id) => {
                let loader = ctx.data_unchecked::<DataLoader<DatabaseLoader<A>>>();
                Some(
                    loader
                        .load_one(CategoryId(ID(category_id.clone())))
                        .await
                        .map_err(|e| anyhow!("Failed to load category via DataLoader: {}", e))?
                        .flatten()
                        .ok_or_else(|| anyhow!("Category with ID {} missing", category_id))?,
                )
            }
        })
    }

    async fn start_time(&self) -> i64 {
        self.rec.start_time as i64
    }

    async fn end_time(&self) -> Option<i64> {
        self.rec.end_time.map(|i| i as i64)
    }

    /// Bumped on every mutation of this period (create, sign-out, admin edit,
    /// delete). Lets a kiosk applying realtime `period.opened`/`period.closed`
    /// messages from `kioskRealtimeToken`'s channel tell a stale message from a
    /// fresh one, and coalesce its own optimistic update with the Ably echo of
    /// the same write.
    async fn version(&self) -> i64 {
        self.rec.version as i64
    }

    async fn created_at(&self) -> Option<i64> {
        self.rec.created_at.map(|t| t as i64)
    }

    async fn updated_at(&self) -> Option<i64> {
        self.rec.updated_at.map(|t| t as i64)
    }

    async fn signed_in_session_id(&self) -> Option<ID> {
        self.rec.signed_in_session_id.clone().map(ID)
    }

    /// The kiosk session that signed this period in, if recorded. `None` for
    /// periods with no recorded sign-in session (older or admin-created periods).
    async fn signed_in_session(&self, ctx: &Context<'_>) -> Result<Option<Session<A>>> {
        load_optional_session(ctx, &self.rec.signed_in_session_id).await
    }

    async fn signed_out_session_id(&self) -> Option<ID> {
        self.rec.signed_out_session_id.clone().map(ID)
    }

    /// The kiosk session that signed this period out, if recorded. `None` for
    /// periods that are still open or were signed out/edited by an admin.
    async fn signed_out_session(&self, ctx: &Context<'_>) -> Result<Option<Session<A>>> {
        load_optional_session(ctx, &self.rec.signed_out_session_id).await
    }

    async fn nitc_event_id(&self, ctx: &Context<'_>) -> Result<Option<String>> {
        let Some(ref event_id) = self.rec.nitc_event_id else {
            return Ok(None);
        };
        let loader = ctx.data_unchecked::<DataLoader<DatabaseLoader<A>>>();
        let event = loader
            .load_one(NitcEventId(event_id.clone()))
            .await
            .map_err(|e| anyhow!("Failed to load NITC event via DataLoader: {}", e))?;
        Ok(event
            .and_then(|e| e.ses_api_nitc_id)
            .map(|id| id.to_string()))
    }

    async fn nitc_export_status(&self, ctx: &Context<'_>) -> Result<Option<NitcExportStatus>> {
        let Some(ref cat_id) = self.rec.category_id else {
            return Ok(None);
        };
        let loader = ctx.data_unchecked::<DataLoader<DatabaseLoader<A>>>();
        let cat = loader
            .load_one(CategoryId(ID(cat_id.clone())))
            .await
            .map_err(|e| anyhow!("Failed to load category via DataLoader: {}", e))?
            .flatten();
        if cat.is_none_or(|c| c.rec.nitc_group_id.is_none()) {
            return Ok(None);
        }
        // Period must be exported and its nitc_event must also be fully synced.
        let synced = if let Some(ref event_id) = self.rec.nitc_event_id {
            if self.rec.nitc_exported_version == Some(self.rec.version) {
                let event = loader
                    .load_one(NitcEventId(event_id.clone()))
                    .await
                    .map_err(|e| anyhow!("Failed to load NITC event via DataLoader: {}", e))?;
                event.is_some_and(|e| e.synced_version == Some(e.version))
            } else {
                false
            }
        } else {
            false
        };
        if synced {
            Ok(Some(NitcExportStatus::Synced))
        } else {
            let location = loader
                .load_one(LocationId(ID(self.rec.location_id.clone())))
                .await
                .map_err(|e| anyhow!("Failed to load location via DataLoader: {}", e))?
                .flatten()
                .ok_or_else(|| anyhow!("Location with ID {} missing", self.rec.location_id))?;
            match location.rec.nitc_enabled {
                Some(cutover) if self.rec.start_time >= cutover => {
                    Ok(Some(NitcExportStatus::Pending))
                }
                _ => Ok(None),
            }
        }
    }
}

#[derive(Enum, Copy, Clone, Eq, PartialEq)]
pub enum NitcExportStatus {
    Synced,
    Pending,
}

pub(super) const DEFAULT_PERIOD_PAGE_SIZE: usize = 100;

pub(super) const MAX_PERIOD_PAGE_SIZE: usize = 1000;

pub(super) fn encode_period_cursor(period: &db::Period) -> String {
    format!("{}:{}", period.start_time, period.id)
}

pub(super) fn decode_period_cursor(cursor: &str) -> Result<db::PeriodCursor> {
    let mut parts = cursor.splitn(2, ':');
    let start_time = parts
        .next()
        .ok_or_else(|| anyhow!("Invalid cursor"))?
        .parse::<u64>()
        .map_err(|_| anyhow!("Invalid cursor"))?;
    let id = parts.next().ok_or_else(|| anyhow!("Invalid cursor"))?;
    if id.is_empty() {
        return Err(anyhow!("Invalid cursor"));
    }

    Ok(db::PeriodCursor {
        start_time,
        id: id.to_string(),
    })
}

/// `QueryRoot`'s fields for this module.
pub struct PeriodsQuery<A>(pub(super) PhantomData<A>);

#[Object]
impl<A: App + HasDb + Send + Sync + 'static> PeriodsQuery<A> {
    #[graphql(guard = "AuthGuard::new(AuthRequirement::Authenticated)")]
    async fn period(
        &self,
        ctx: &Context<'_>,
        #[graphql(desc = "ID for the period to look up")] id: ID,
    ) -> Result<Period<A>> {
        if id.is_empty() {
            return Err(anyhow!("Period ID cannot be empty"));
        }
        let app = ctx.data_unchecked::<Arc<A>>().clone();
        let rec = app
            .db()
            .get_periods(&[&id])
            .await?
            .into_iter()
            .next()
            .flatten()
            .ok_or_else(|| anyhow!("Period with ID {:?} missing", id))?;
        require_location_access(ctx, &rec.location_id)?;
        Ok(Period::new(rec))
    }

    /// The single period the caller's edit-link token grants access to.
    ///
    /// This is the entry point for member-facing edit links delivered by SMS/email.
    /// The `slp_` token in the `Authorization` header *is* the scope, so there is no
    /// id argument and no other period is reachable — the caller only ever learns
    /// about the one period their link was issued for.
    #[graphql(guard = "AuthGuard::new(AuthRequirement::PeriodLink)")]
    async fn linked_period(&self, ctx: &Context<'_>) -> Result<Period<A>> {
        let Some(AuthInfo::PeriodLink { period_id }) = ctx.data_opt::<AuthInfo>() else {
            // Unreachable behind the guard, but fail closed rather than assume.
            return Err(anyhow!("Must provide a period edit-link token"));
        };
        let app = ctx.data_unchecked::<Arc<A>>().clone();
        app.db()
            .get_periods(&[period_id])
            .await?
            .into_iter()
            .next()
            .flatten()
            // A token grants access to exactly one period; if it's gone (hard- or
            // soft-deleted) the token is no longer usable, so keep the error
            // uniform with the rest of `resolve_period_link_token`'s failure modes.
            .filter(|p| p.deleted.is_none())
            .ok_or_else(|| anyhow!("Invalid or expired token"))
            .map(Period::new)
    }
}

/// Longest entry a member-facing edit link may set. The admin form only *warns*
/// past 24h, but an admin can be trusted to mean it; a link holder correcting
/// their own attendance cannot plausibly need longer, so this is a hard stop.
const LINK_EDIT_MAX_DURATION_S: i64 = 24 * 60 * 60;

/// Bound the span an edit link may set. Callers check `start_time < end_time`
/// first, so this only has to catch the upper end.
fn validate_link_edit_duration(start_time: i64, end_time: i64) -> Result<()> {
    if end_time - start_time > LINK_EDIT_MAX_DURATION_S {
        return Err(anyhow!("A time entry cannot be longer than 24 hours"));
    }
    Ok(())
}

/// `MutationRoot`'s fields for this module.
pub struct PeriodsMutation<A> {
    pub(super) app: Arc<A>,
}

#[Object]
impl<A: App + HasDb + HasQueues + HasMail + HasRealtime + Send + Sync + 'static>
    PeriodsMutation<A>
{
    #[graphql(guard = "AuthGuard::new(AuthRequirement::UserOrApiToken)")]
    async fn create_period(
        &self,
        ctx: &Context<'_>,
        person_id: ID,
        location_id: ID,
        category_id: ID,
        start_time: i64,
        end_time: i64,
        comment: Option<String>,
    ) -> Result<Period<A>> {
        require_writable(ctx)?;
        if start_time >= end_time {
            return Err(anyhow!("start_time must be before end_time"));
        }
        require_location_write_access(ctx, &location_id)?;
        let location = self
            .app
            .db()
            .get_locations(&[&location_id])
            .await?
            .into_iter()
            .next()
            .flatten()
            .ok_or_else(|| anyhow!("Location {:?} not found", location_id))?;
        let person = self
            .app
            .db()
            .get_persons(&[&person_id])
            .await?
            .into_iter()
            .next()
            .flatten()
            .ok_or_else(|| anyhow!("Person {:?} not found", person_id))?;
        let category = self
            .app
            .db()
            .get_categories(&[&category_id])
            .await?
            .into_iter()
            .next()
            .flatten()
            .ok_or_else(|| anyhow!("Category {:?} not found", category_id))?;

        let rec = self
            .app
            .db()
            .create_period(
                &person_id,
                &location_id,
                &category_id,
                start_time as u64,
                end_time as u64,
                comment.as_deref(),
            )
            .await?;

        // Newly created period is not yet assigned to any NITC event.
        enqueue_nitc_export(self.app.as_ref(), &rec.id, None).await?;

        // A directly-created period represents a completed check-in/sign-out pair that
        // never went through a kiosk, so feed both halves into badge progress here.
        apply_badge_events_for_period(
            self.app.as_ref(),
            &person,
            &location,
            start_time as u64,
            end_time as u64,
            &category,
        )
        .await;

        Ok(Period::new(rec))
    }

    #[graphql(guard = "AuthGuard::new(AuthRequirement::User)")]
    async fn update_period(
        &self,
        ctx: &Context<'_>,
        id: ID,
        person_id: ID,
        location_id: ID,
        category_id: ID,
        start_time: i64,
        end_time: i64,
        // Three-state: omit to leave the comment unchanged, pass `null` to clear
        // it, or pass a string to set it. Omitting keeps existing callers working.
        comment: MaybeUndefined<String>,
    ) -> Result<Period<A>> {
        require_writable(ctx)?;
        if start_time >= end_time {
            return Err(anyhow!("start_time must be before end_time"));
        }
        let existing = self
            .app
            .db()
            .get_periods(&[&id])
            .await?
            .into_iter()
            .next()
            .flatten()
            .ok_or_else(|| anyhow!("Period with ID {:?} missing", id))?;
        if existing.guest_name.is_some() {
            return Err(anyhow!("Cannot edit a guest period"));
        }
        require_location_write_access(ctx, &existing.location_id)?;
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
            .db()
            .get_persons(&[&person_id])
            .await?
            .into_iter()
            .next()
            .flatten()
            .ok_or_else(|| anyhow!("Person {:?} not found", person_id))?;
        self.app
            .db()
            .get_categories(&[&category_id])
            .await?
            .into_iter()
            .next()
            .flatten()
            .ok_or_else(|| anyhow!("Category {:?} not found", category_id))?;

        let comment = match &comment {
            MaybeUndefined::Undefined => None,
            MaybeUndefined::Null => Some(None),
            MaybeUndefined::Value(comment) => Some(Some(comment.as_str())),
        };
        self.app
            .db()
            .update_period(
                &id,
                db::PeriodUpdateShape::Fields {
                    person_id: &person_id,
                    location_id: &location_id,
                    category_id: &category_id,
                    start_time,
                    end_time,
                    comment,
                },
            )
            .await?;
        // Straight after the save: were a later step to fail, a retry would find it closed
        // already and never count it.
        note_signed_out(ctx, &existing);

        let rec = self.app.db().get_periods(&[&id]).await?;
        let period = rec
            .into_iter()
            .next()
            .flatten()
            .ok_or_else(|| anyhow!("Period with ID {:?} missing", id))?;

        enqueue_nitc_export(
            self.app.as_ref(),
            &period.id,
            existing.nitc_event_id.as_deref(),
        )
        .await?;
        // This mutation always sets an end_time, so it closes the period exactly
        // when it was previously open and not deleted. Publish to the *old*
        // location (`existing`), because the edit may have moved the period to
        // a different one, and the old location's kiosk is what has it open.
        if existing.end_time.is_none() && existing.deleted.is_none() {
            publish_period_closed(
                self.app.as_ref(),
                ctx,
                &existing.location_id,
                &period,
                false,
            )
            .await;
        }
        Ok(Period::new(period))
    }

    // Also reachable with an `slp_` edit link, which authorises exactly one period.
    // Ordered `PeriodLink` first only so the failure message for everyone else stays
    // the familiar "Must provide user token".
    #[graphql(
        guard = "AuthGuard::new(AuthRequirement::PeriodLink).or(AuthGuard::new(AuthRequirement::User))"
    )]
    async fn update_period_time_category(
        &self,
        ctx: &Context<'_>,
        id: ID,
        start_time: i64,
        end_time: i64,
        category_id: ID,
        // Three-state: omit to leave the comment unchanged, pass `null` to clear
        // it, or pass a string to set it. Omitting keeps existing callers working.
        comment: MaybeUndefined<String>,
    ) -> Result<Period<A>> {
        require_writable(ctx)?;
        if start_time >= end_time {
            return Err(anyhow!("start_time must be before end_time"));
        }
        let existing = self
            .app
            .db()
            .get_periods(&[&id])
            .await?
            .into_iter()
            .next()
            .flatten()
            .ok_or_else(|| anyhow!("Period with ID {:?} missing", id))?;
        if existing.guest_name.is_some() {
            return Err(anyhow!("Cannot edit a guest period"));
        }
        require_period_write_access(ctx, &existing)?;

        // A member-facing edit link is deliberately narrower than an admin edit: it
        // corrects the times and category of its own entry, nothing else.
        let via_link = matches!(
            ctx.data_opt::<AuthInfo>(),
            Some(AuthInfo::PeriodLink { .. })
        );
        if via_link {
            // A token grants access to exactly one period; if it's since been
            // deleted the token is no longer usable, mirroring `linked_period`.
            if existing.deleted.is_some() {
                return Err(anyhow!("Invalid or expired token"));
            }
            if !matches!(comment, MaybeUndefined::Undefined) {
                return Err(anyhow!("An edit link cannot change the comment"));
            }
            validate_link_edit_duration(start_time, end_time)?;
        }

        let category = self
            .app
            .db()
            .get_categories(&[&category_id])
            .await?
            .into_iter()
            .next()
            .flatten()
            .ok_or_else(|| anyhow!("Category {:?} not found", category_id))?;
        // Admins may keep a retired category (it may already be the period's own);
        // a member picking from the link's list may only choose a current one.
        if via_link && !category.enabled {
            return Err(anyhow!("Category {:?} is not available", category_id));
        }

        let comment = match &comment {
            MaybeUndefined::Undefined => None,
            MaybeUndefined::Null => Some(None),
            MaybeUndefined::Value(comment) => Some(Some(comment.as_str())),
        };
        self.app
            .db()
            .update_period(
                &id,
                db::PeriodUpdateShape::TimeCategory {
                    start_time,
                    end_time,
                    category_id: &category_id,
                    // Admin edit, not a kiosk sign-out: leave the session reference untouched.
                    signed_out_session_id: None,
                    comment,
                    expected_version: None,
                },
            )
            .await?;
        note_signed_out(ctx, &existing);

        let rec = self.app.db().get_periods(&[&id]).await?;
        let period = rec
            .into_iter()
            .next()
            .flatten()
            .ok_or_else(|| anyhow!("Period with ID {:?} missing", id))?;

        enqueue_nitc_export(
            self.app.as_ref(),
            &period.id,
            existing.nitc_event_id.as_deref(),
        )
        .await?;
        // Always sets an end_time; see `update_period` above for why this
        // publishes only when the period was previously open, and to the old
        // location.
        if existing.end_time.is_none() && existing.deleted.is_none() {
            publish_period_closed(
                self.app.as_ref(),
                ctx,
                &existing.location_id,
                &period,
                false,
            )
            .await;
        }
        Ok(Period::new(period))
    }

    /// Admin edit of a guest (non-member) period: name, times, and comment.
    /// A guest period has no person and no category, so those are never touched
    /// here — member periods go through `update_period` /
    /// `update_period_time_category`, which reject guests.
    #[graphql(guard = "AuthGuard::new(AuthRequirement::User)")]
    async fn update_guest_period(
        &self,
        ctx: &Context<'_>,
        id: ID,
        guest_name: String,
        start_time: i64,
        end_time: i64,
        // Three-state: omit to leave the comment unchanged, pass `null` to clear
        // it, or pass a string to set it.
        comment: MaybeUndefined<String>,
    ) -> Result<Period<A>> {
        require_writable(ctx)?;
        if start_time >= end_time {
            return Err(anyhow!("start_time must be before end_time"));
        }
        let guest_name = guest_name.trim();
        if guest_name.is_empty() {
            return Err(anyhow!("Guest name is required"));
        }
        if guest_name.chars().count() > 100 {
            return Err(anyhow!("Guest name is too long"));
        }
        let existing = self
            .app
            .db()
            .get_periods(&[&id])
            .await?
            .into_iter()
            .next()
            .flatten()
            .ok_or_else(|| anyhow!("Period with ID {:?} missing", id))?;
        if existing.guest_name.is_none() {
            return Err(anyhow!("Not a guest period"));
        }
        require_location_write_access(ctx, &existing.location_id)?;

        let comment = match &comment {
            MaybeUndefined::Undefined => None,
            MaybeUndefined::Null => Some(None),
            MaybeUndefined::Value(comment) => Some(Some(comment.as_str())),
        };
        self.app
            .db()
            .update_period(
                &id,
                db::PeriodUpdateShape::Guest {
                    guest_name,
                    start_time,
                    end_time,
                    comment,
                },
            )
            .await?;
        note_signed_out(ctx, &existing);

        let period = self
            .app
            .db()
            .get_periods(&[&id])
            .await?
            .into_iter()
            .next()
            .flatten()
            .ok_or_else(|| anyhow!("Period with ID {:?} missing", id))?;
        // Always sets an end_time; see `update_period` above for why this
        // publishes only when the period was previously open.
        if existing.end_time.is_none() && existing.deleted.is_none() {
            publish_period_closed(
                self.app.as_ref(),
                ctx,
                &existing.location_id,
                &period,
                false,
            )
            .await;
        }
        Ok(Period::new(period))
    }

    /// Email the member a reminder to check one of their time entries, with a
    /// short-lived link that lets them correct it themselves.
    ///
    /// Issues a fresh `slp_` token each time, so a member who lost or expired an
    /// earlier link just needs another press. Returns the address it was sent to
    /// (useful confirmation for the admin who pressed the button).
    #[graphql(guard = "AuthGuard::new(AuthRequirement::User)")]
    async fn send_period_edit_link(&self, ctx: &Context<'_>, id: ID) -> Result<String> {
        require_writable(ctx)?;
        let period = self
            .app
            .db()
            .get_periods(&[&id])
            .await?
            .into_iter()
            .next()
            .flatten()
            .ok_or_else(|| anyhow!("Period with ID {:?} missing", id))?;
        require_location_write_access(ctx, &period.location_id)?;
        if period.deleted.is_some() {
            return Err(anyhow!("Cannot send an edit link for a deleted period"));
        }
        // Checked before anything else costly, and before a token is minted, so a
        // rejected press leaves no trace.
        crate::period_link::check_reminder_cooldown(self.app.db(), &id).await?;

        let Some(person_id) = period.person_id.clone() else {
            return Err(anyhow!(
                "This entry belongs to a guest, who has no member record to email"
            ));
        };
        let person = self
            .app
            .db()
            .get_persons(&[&person_id])
            .await?
            .into_iter()
            .next()
            .flatten()
            .ok_or_else(|| anyhow!("Person with ID {person_id} missing"))?;
        let email = person
            .email
            .as_deref()
            .map(str::trim)
            .filter(|e| !e.is_empty())
            .ok_or_else(|| {
                anyhow!(
                    "{} {} has no email address on record",
                    person.first_name,
                    person.last_name
                )
            })?
            .to_string();

        let location = self
            .app
            .db()
            .get_locations(&[&period.location_id])
            .await?
            .into_iter()
            .next()
            .flatten();
        let location_name = location
            .as_ref()
            .map(|l| l.name.as_str())
            .unwrap_or("your unit");

        let category = match &period.category_id {
            Some(category_id) => self
                .app
                .db()
                .get_categories(&[category_id])
                .await?
                .into_iter()
                .next()
                .flatten(),
            None => None,
        };

        // An open entry's email is a "still signed in" reminder, which the member
        // can turn off on their settings page.
        if period.end_time.is_none() && person.signed_in_reminders_off_at.is_some() {
            return Err(ApiError::bad_request(format!(
                "{} {} has turned off emails reminding them to sign out",
                person.first_name, person.last_name
            ))
            .into());
        }

        let token = crate::period_link::issue_period_link_token(self.app.db(), &id).await?;
        let url = crate::period_link::edit_link_url(&token);
        let settings_token = crate::member_settings::issue_token(
            self.app.db(),
            &person.id,
            crate::member_settings::LINK_LIFETIME_S,
        )
        .await?;
        let settings_url = crate::member_settings::settings_url(&settings_token, &email);
        // Shared with the automated open-period notice, so Remind on an open entry
        // sends exactly the wording the job does.
        let subject = crate::period_email::subject(period.end_time);
        let body = crate::period_email::build(&crate::period_email::PeriodEmail {
            first_name: &person.first_name,
            location_name,
            category_name: category.as_ref().map(|c| c.name.as_str()),
            start_time: period.start_time,
            end_time: period.end_time,
            url: &url,
            settings_url: &settings_url,
        });

        info!(period_id = %id.as_str(), "Sending period edit link to {}", email);
        self.app
            .mail()
            .send_plain_text(
                crate::mail::EmailKind::PeriodEditLink,
                &email,
                subject,
                &body,
            )
            .await
            .map_err(|e| anyhow!("Couldn't send the email: {e:#}"))?;

        // The email has already gone, so a failure to stamp the cooldown must not
        // fail the mutation — that would tell the admin it didn't send and invite a
        // second one. Worst case the cooldown doesn't apply to this send.
        if let Err(e) =
            crate::period_link::record_reminder_sent(self.app.db(), &id, crate::clock::now_sec())
                .await
        {
            warn!(
                "Failed to record reminder cooldown for period {}: {:#}",
                id.as_str(),
                e
            );
        }

        Ok(email)
    }

    #[graphql(guard = "AuthGuard::new(AuthRequirement::User)")]
    async fn delete_period(&self, ctx: &Context<'_>, id: ID) -> Result<bool> {
        require_writable(ctx)?;
        let existing = self
            .app
            .db()
            .get_periods(&[&id])
            .await?
            .into_iter()
            .next()
            .flatten()
            .ok_or_else(|| anyhow!("Period with ID {:?} missing", id))?;
        require_location_write_access(ctx, &existing.location_id)?;

        let new_version = self
            .app
            .db()
            .update_period(&id, db::PeriodUpdateShape::Delete)
            .await?;
        enqueue_nitc_export(self.app.as_ref(), &id, existing.nitc_event_id.as_deref()).await?;
        // Only a still-open, non-deleted period disappears from a kiosk's list
        // as a result of this: a closed period was never shown there anyway.
        if existing.end_time.is_none() && existing.deleted.is_none() {
            let mut closed = existing.clone();
            closed.version = new_version;
            publish_period_closed(self.app.as_ref(), ctx, &existing.location_id, &closed, true)
                .await;
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    mod link_edit_duration {
        use super::super::{LINK_EDIT_MAX_DURATION_S, validate_link_edit_duration};

        #[test]
        fn accepts_a_normal_shift() {
            assert!(validate_link_edit_duration(1_000, 1_000 + 3 * 3600).is_ok());
        }

        #[test]
        fn accepts_exactly_the_limit() {
            assert!(validate_link_edit_duration(1_000, 1_000 + LINK_EDIT_MAX_DURATION_S).is_ok());
        }

        #[test]
        fn rejects_one_second_over_the_limit() {
            assert!(
                validate_link_edit_duration(1_000, 1_000 + LINK_EDIT_MAX_DURATION_S + 1).is_err()
            );
        }

        #[test]
        fn rejects_a_wildly_long_entry() {
            // A member dragging the end date out by a year is the case this exists for.
            assert!(validate_link_edit_duration(0, 365 * 24 * 3600).is_err());
        }
    }
}

//! Attendance periods.

use super::auth::{AuthGuard, AuthRequirement, require_location_access};
use super::categories::Category;
use super::dataloader::DatabaseLoader;
use super::locations::Location;
use super::people::Person;
use super::sessions::Session;
use super::{CategoryId, LocationId, NitcEventId, PersonId, SessionId};
use crate::app::App;
use crate::app::HasDb;
use crate::auth::AuthInfo;
use crate::db;
use crate::db::PeriodStore;
use anyhow::Result;
use anyhow::anyhow;
use async_graphql::Context;
use async_graphql::Enum;
use async_graphql::ID;
use async_graphql::Object;
use async_graphql::dataloader::DataLoader;
use std::marker::PhantomData;
use std::sync::Arc;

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

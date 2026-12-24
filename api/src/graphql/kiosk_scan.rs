//! Signing members and guests in and out at a kiosk.

use anyhow::{Result, anyhow};
use async_graphql::dataloader::DataLoader;
use async_graphql::{Context, Enum, ID, Object, SimpleObject};
use std::sync::Arc;
use tracing::warn;

use super::PersonId;
use super::auth::{AuthGuard, AuthRequirement, require_location_write_access, require_writable};
use super::dataloader::DatabaseLoader;
use super::error::{ApiError, ErrorCode};
use super::events::{
    enqueue_nitc_export, note_signed_in, note_signed_out, publish_period_closed,
    publish_period_opened,
};
use super::kiosk_badges::{BadgeAward, TrophyChange, award_kiosk_badges, kiosk_trophy_changes};
use super::people::Person;
use super::periods::Period;
use super::quick_pick::{QuickPick, build_quick_pick};
use crate::app::{App, HasDb, HasQueues, HasRealtime};
use crate::auth::AuthInfo;
use crate::badges;
use crate::db::{self, CategoryStore, PeriodStore, PersonStore};

#[derive(Enum, Copy, Clone, Eq, PartialEq)]
enum RegisterState {
    NotFound,
    SignedIn,
    SignOutPending,
    /// The member is not a member of this unit (primary or otherwise) and would have been signed in here, but
    /// the kiosk asked to confirm that first (`confirmVisitor`). Nothing was
    /// written; `person` says who the number belongs to.
    ConfirmVisitor,
}

#[derive(SimpleObject)]
struct RegisterResult<A: App + HasDb + Send + Sync + 'static> {
    state: RegisterState,
    period: Option<Period<A>>,
    /// Shortcuts for the sign-out category screen, saving the kiosk a round trip.
    ///
    /// Only ever populated when `state` is `SIGN_OUT_PENDING` and the caller asked
    /// for it via `quickPick: true` — in any other case there is no sign-out screen
    /// to fill in, and computing it would be wasted reads on the scan path. Null is
    /// also what a failed build returns, so the kiosk falls back to the full
    /// category tree rather than failing the scan.
    quick_pick: Option<QuickPick<A>>,
    /// Who the member number belongs to. Only populated when `state` is
    /// `CONFIRM_VISITOR`; otherwise read it from `period.person`.
    person: Option<Person<A>>,
    /// Badges to celebrate on this sign-in: everything the member has earned and not
    /// yet seen. Empty unless the kiosk, its location and at least one of the member's
    /// units (primary or secondary) all have gamification on, and always empty for a
    /// sign-out pending.
    awarded_badges: Vec<BadgeAward>,
    /// Unit trophies this sign-in took, and those the member took or lost since their
    /// last scan. Under the same conditions as `awardedBadges`; always empty for a
    /// sign-out pending.
    trophy_changes: Vec<TrophyChange>,
}

#[derive(SimpleObject)]
struct ScanSignOutResult<A: App + HasDb + Send + Sync + 'static> {
    period: Period<A>,
    /// Badges to celebrate on this sign-out; see `RegisterResult.awardedBadges`.
    awarded_badges: Vec<BadgeAward>,
    /// Unit trophies the member took or lost since their last scan; see
    /// `RegisterResult.trophyChanges`.
    trophy_changes: Vec<TrophyChange>,
}

/// `MutationRoot`'s fields for this module.
pub struct KioskScanMutation<A> {
    pub(super) app: Arc<A>,
}

impl<A: App + HasDb + HasQueues + HasRealtime + Send + Sync + 'static> KioskScanMutation<A> {
    /// The sign-out both kiosk sign-out mutations share: writes the end time and
    /// category, queues the NITC export and tells the location's kiosks. Returns the
    /// updated period.
    async fn sign_out_at_kiosk(
        &self,
        ctx: &Context<'_>,
        id: &ID,
        start_time: i64,
        end_time: i64,
        category_id: &ID,
    ) -> Result<db::Period> {
        require_writable(ctx)?;
        if start_time >= end_time {
            // Surfaced verbatim on the kiosk transaction log, so keep it readable.
            return Err(anyhow!("start time must be before end time"));
        }
        let session_id = match ctx.data_opt::<AuthInfo>() {
            Some(AuthInfo::Session { id, .. }) => id.clone(),
            _ => return Err(anyhow!("Cannot call scan_sign_out without session auth")),
        };
        let rec = self.app.db().get_periods(&[id]).await?;
        let mut rec = rec
            .into_iter()
            .next()
            .flatten()
            .ok_or_else(|| anyhow!("Period with ID {:?} missing", id))?;
        require_location_write_access(ctx, &rec.location_id)?;
        self.app
            .db()
            .get_categories(&[category_id])
            .await?
            .into_iter()
            .next()
            .flatten()
            .ok_or_else(|| anyhow!("Category {:?} not found", category_id))?;
        let new_version = self
            .app
            .db()
            .update_period(
                &rec.id,
                db::PeriodUpdateShape::TimeCategory {
                    start_time,
                    end_time,
                    category_id,
                    signed_out_session_id: Some(&session_id),
                    // Kiosk sign-out: leave any existing comment untouched.
                    comment: None,
                    expected_version: None,
                },
            )
            .await?;
        note_signed_out(ctx, &rec);
        rec.start_time = start_time as u64;
        rec.end_time = Some(end_time as u64);
        rec.category_id = Some(category_id.to_string());
        rec.signed_out_session_id = Some(session_id);
        rec.version = new_version;

        // rec is the pre-update record (only local field copies were changed above), so
        // rec.nitc_event_id is still the event the period was assigned to before this sign-out.
        enqueue_nitc_export(self.app.as_ref(), &rec.id, rec.nitc_event_id.as_deref()).await?;
        publish_period_closed(self.app.as_ref(), ctx, &rec.location_id, &rec, false).await;
        Ok(rec)
    }

    /// Credit a kiosk sign-out to the member's badges (see `award_kiosk_badges`).
    /// Guests carry no `person_id`, so there is nobody to credit.
    async fn award_sign_out_badges(
        &self,
        ctx: &Context<'_>,
        rec: &db::Period,
        display: bool,
    ) -> Vec<BadgeAward> {
        let (Some(person_id), Some(AuthInfo::Session { id: session_id, .. })) =
            (rec.person_id.as_deref(), ctx.data_opt::<AuthInfo>())
        else {
            return vec![];
        };
        award_kiosk_badges(
            self.app.as_ref(),
            session_id,
            &rec.location_id,
            person_id,
            badges::BadgeEvent::SignOut,
            rec.category_id.as_deref(),
            rec.end_time.map(|end_time| (rec.start_time, end_time)),
            display,
        )
        .await
    }

    /// The `SIGN_OUT_PENDING` result for an open member period at this kiosk's
    /// location, shared by `scanRegister2` and `scanStartSignOut`. Writes nothing.
    async fn sign_out_pending(
        &self,
        location_id: &str,
        person_id: &str,
        period: db::Period,
        quick_pick: Option<bool>,
    ) -> RegisterResult<A> {
        // The person is signed in *here*, which is the whole authorization for the
        // quick-pick: it is only ever built for someone standing at this kiosk, so
        // their own history is fair game even when they belong to another unit.
        let quick_pick = if quick_pick.unwrap_or(false) {
            match build_quick_pick(self.app.as_ref(), location_id, person_id).await {
                Ok(qp) => Some(qp),
                // Never fail a sign-out over a shortcut list. The kiosk treats a null
                // quick-pick as "nothing to suggest" and shows the full category tree.
                Err(e) => {
                    warn!("failed to build quick pick for person {person_id}: {e:?}");
                    None
                }
            }
        } else {
            None
        };

        RegisterResult {
            state: RegisterState::SignOutPending,
            period: Some(Period::new(period)),
            quick_pick,
            person: None,
            awarded_badges: vec![],
            trophy_changes: vec![],
        }
    }
}

#[Object]
impl<A: App + HasDb + HasQueues + HasRealtime + Send + Sync + 'static> KioskScanMutation<A> {
    // scan functions
    #[graphql(guard = "AuthGuard::new(AuthRequirement::Session)")]
    async fn scan_register2(
        &self,
        ctx: &Context<'_>,
        #[graphql(name = "memberNumber")] registration_number: String,
        #[graphql(
            desc = "Also compute the sign-out quick-pick shortcuts (see RegisterResult.quickPick). \
                    Opt-in: it costs extra reads, and a kiosk with the quick-pick screen turned \
                    off has no use for them."
        )]
        quick_pick: Option<bool>,
        #[graphql(
            desc = "Before signing in a member who doesn't belong to this kiosk's location (not \
                    their primary unit or one of their other units), return `CONFIRM_VISITOR` instead and write nothing, so the kiosk can \
                    check a mistyped number isn't about to sign in the wrong person. The \
                    kiosk repeats the call without it once they confirm. Has no effect on \
                    a sign-out, which shows the member's name before anything is written."
        )]
        confirm_visitor: Option<bool>,
    ) -> Result<RegisterResult<A>> {
        require_writable(ctx)?;

        let registration_number = registration_number.trim();
        if registration_number.is_empty() {
            return Err(anyhow!("registration_number cannot be empty"));
        }

        let auth = ctx.data_opt::<AuthInfo>();
        let (session_id, location_id) = match auth {
            Some(AuthInfo::Session { id, location }) => (id, location),
            _ => {
                return Err(anyhow!("Cannot call scan_register2 without session auth"));
            }
        };

        let matches = self
            .app
            .db()
            .get_person_id_by_registration_number(registration_number)
            .await?;
        let Some(person_id) = db::at_most_one(matches, || {
            format!("Multiple people share registration number {registration_number}")
        })?
        else {
            return Ok(RegisterResult {
                state: RegisterState::NotFound,
                period: None,
                quick_pick: None,
                person: None,
                awarded_badges: vec![],
                trophy_changes: vec![],
            });
        };

        // lookup most recent unfinished period for this person scoped to this session's location
        let existing_unfinished_period = self
            .app
            .db()
            .list_periods_for_person(
                &person_id,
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
            .next();

        if let Some(period) = existing_unfinished_period {
            // already signed in — return pending state without modifying the period
            Ok(self
                .sign_out_pending(location_id, &person_id, period, quick_pick)
                .await)
        } else {
            if confirm_visitor.unwrap_or(false) {
                let loader = ctx.data_unchecked::<DataLoader<DatabaseLoader<A>>>();
                let person = loader
                    .load_one(PersonId(ID(person_id.clone())))
                    .await
                    .map_err(|e| anyhow!("Failed to load person via DataLoader: {}", e))?
                    .flatten()
                    .ok_or_else(|| anyhow!("Person with ID {person_id} missing"))?;
                if !person.rec.is_member_of(location_id) {
                    return Ok(RegisterResult {
                        state: RegisterState::ConfirmVisitor,
                        period: None,
                        quick_pick: None,
                        person: Some(person),
                        awarded_badges: vec![],
                        trophy_changes: vec![],
                    });
                }
            }

            // no existing unfinished period, so sign them in
            let rec = self
                .app
                .db()
                .start_period_for_person_location(&person_id, location_id, Some(session_id), None)
                .await?;
            note_signed_in(ctx, &rec);
            publish_period_opened(self.app.as_ref(), ctx, location_id, &rec).await;

            // A kiosk that predates badges doesn't select `awardedBadges`; anything earned
            // stays uncelebrated until it is shown somewhere that can.
            let display = ctx.look_ahead().field("awardedBadges").exists();
            let awarded_badges = award_kiosk_badges(
                self.app.as_ref(),
                session_id,
                location_id,
                &person_id,
                badges::BadgeEvent::CheckIn,
                None,
                None,
                display,
            )
            .await;
            // Likewise a kiosk that doesn't select `trophyChanges` still makes claims, but
            // leaves the member's unseen changes for a kiosk that can show them.
            let show_trophies = ctx.look_ahead().field("trophyChanges").exists();
            let trophy_changes = kiosk_trophy_changes(
                self.app.as_ref(),
                session_id,
                location_id,
                &person_id,
                Some(&rec),
                show_trophies,
            )
            .await;

            Ok(RegisterResult {
                state: RegisterState::SignedIn,
                period: Some(Period::new(rec)),
                quick_pick: None,
                person: None,
                awarded_badges,
                trophy_changes,
            })
        }
    }

    /// Start signing out one specific open member period, picked from the kiosk's
    /// signed-in list rather than by scanning a member number. Returns the same
    /// `SIGN_OUT_PENDING` result as `scanRegister2`, so the kiosk carries on to
    /// `scanSignOut` exactly as after a scan.
    ///
    /// Unlike `scanRegister2` this never signs anyone in, and it acts on the period
    /// named rather than the person's newest open one. A row the kiosk shows from a
    /// stale list is refused instead: `NOT_FOUND` when the period is gone or deleted,
    /// `CONFLICT` when it is already signed out, `BAD_REQUEST` for a guest period
    /// (which `scanGuestSignOut` closes). Nothing is written.
    #[graphql(guard = "AuthGuard::new(AuthRequirement::Session)")]
    async fn scan_start_sign_out(
        &self,
        ctx: &Context<'_>,
        id: ID,
        #[graphql(desc = "As for `scanRegister2`'s `quickPick`.")] quick_pick: Option<bool>,
    ) -> Result<RegisterResult<A>> {
        require_writable(ctx)?;

        let location_id = match ctx.data_opt::<AuthInfo>() {
            Some(AuthInfo::Session { location, .. }) => location,
            _ => {
                return Err(anyhow!(
                    "Cannot call scan_start_sign_out without session auth"
                ));
            }
        };

        // Surfaced on the kiosk, so the messages describe the row, not the record.
        let period = self
            .app
            .db()
            .get_periods(&[&id])
            .await?
            .into_iter()
            .next()
            .flatten()
            .filter(|p| p.deleted.is_none())
            .ok_or_else(|| ApiError::new(ErrorCode::NotFound, "That sign-in no longer exists"))?;
        require_location_write_access(ctx, &period.location_id)?;
        let Some(person_id) = period.person_id.clone() else {
            return Err(ApiError::bad_request("Not a member sign-in").into());
        };
        if period.end_time.is_some() {
            return Err(ApiError::new(ErrorCode::Conflict, "Already signed out").into());
        }

        Ok(self
            .sign_out_pending(location_id, &person_id, period, quick_pick)
            .await)
    }

    #[graphql(guard = "AuthGuard::new(AuthRequirement::Session)")]
    async fn scan_sign_out(
        &self,
        ctx: &Context<'_>,
        id: ID,
        start_time: i64,
        end_time: i64,
        category_id: ID,
    ) -> Result<Period<A>> {
        let rec = self
            .sign_out_at_kiosk(ctx, &id, start_time, end_time, &category_id)
            .await?;
        // A kiosk calling this one can't show awards, so anything earned waits for the
        // member's next scan at a kiosk that can (one using `scanSignOutWithBadges`).
        self.award_sign_out_badges(ctx, &rec, false).await;
        Ok(Period::new(rec))
    }

    /// `scanSignOut` for a kiosk that celebrates badges: the same sign-out, plus the
    /// badges the member has earned and not yet seen. Empty unless the kiosk, its
    /// location and at least one of the member's units all have gamification on.
    #[graphql(guard = "AuthGuard::new(AuthRequirement::Session)")]
    async fn scan_sign_out_with_badges(
        &self,
        ctx: &Context<'_>,
        id: ID,
        start_time: i64,
        end_time: i64,
        category_id: ID,
    ) -> Result<ScanSignOutResult<A>> {
        let rec = self
            .sign_out_at_kiosk(ctx, &id, start_time, end_time, &category_id)
            .await?;
        let awarded_badges = self.award_sign_out_badges(ctx, &rec, true).await;
        let trophy_changes = match (rec.person_id.as_deref(), ctx.data_opt::<AuthInfo>()) {
            (Some(person_id), Some(AuthInfo::Session { id: session_id, .. })) => {
                let show = ctx.look_ahead().field("trophyChanges").exists();
                kiosk_trophy_changes(
                    self.app.as_ref(),
                    session_id,
                    &rec.location_id,
                    person_id,
                    None,
                    show,
                )
                .await
            }
            _ => vec![],
        };
        Ok(ScanSignOutResult {
            period: Period::new(rec),
            awarded_badges,
            trophy_changes,
        })
    }

    /// Sign in a guest (non-member) at the kiosk. Creates an open period with no
    /// person and no category, so it never enters per-person views or the NITC export.
    #[graphql(guard = "AuthGuard::new(AuthRequirement::Session)")]
    async fn scan_guest_sign_in(
        &self,
        ctx: &Context<'_>,
        name: String,
        reason: Option<String>,
    ) -> Result<Period<A>> {
        require_writable(ctx)?;

        let (session_id, location_id) = match ctx.data_opt::<AuthInfo>() {
            Some(AuthInfo::Session { id, location }) => (id, location),
            _ => {
                return Err(anyhow!(
                    "Cannot call scan_guest_sign_in without session auth"
                ));
            }
        };

        let name = name.trim();
        if name.is_empty() {
            return Err(anyhow!("Guest name is required"));
        }
        if name.chars().count() > 100 {
            return Err(anyhow!("Guest name is too long"));
        }
        let reason = reason.as_deref().map(str::trim).filter(|r| !r.is_empty());
        if let Some(reason) = reason
            && reason.chars().count() > 500
        {
            return Err(anyhow!("Reason is too long"));
        }

        let rec = self
            .app
            .db()
            .start_guest_period(location_id, name, reason, session_id)
            .await?;
        note_signed_in(ctx, &rec);
        publish_period_opened(self.app.as_ref(), ctx, location_id, &rec).await;
        Ok(Period::new(rec))
    }

    /// Sign out a guest period from the kiosk. Only closes guest periods (no person,
    /// no category), so it can never be used to close a member period.
    #[graphql(guard = "AuthGuard::new(AuthRequirement::Session)")]
    async fn scan_guest_sign_out(&self, ctx: &Context<'_>, id: ID) -> Result<Period<A>> {
        require_writable(ctx)?;

        let session_id = match ctx.data_opt::<AuthInfo>() {
            Some(AuthInfo::Session { id, .. }) => id.clone(),
            _ => {
                return Err(anyhow!(
                    "Cannot call scan_guest_sign_out without session auth"
                ));
            }
        };

        let rec = self
            .app
            .db()
            .get_periods(&[&id])
            .await?
            .into_iter()
            .next()
            .flatten()
            .ok_or_else(|| anyhow!("Period with ID {:?} missing", id))?;

        require_location_write_access(ctx, &rec.location_id)?;
        if rec.guest_name.is_none() {
            return Err(anyhow!("Not a guest period"));
        }
        if rec.deleted.is_some() {
            return Err(anyhow!("Guest period has been deleted"));
        }
        if rec.end_time.is_some() {
            return Err(anyhow!("Guest already signed out"));
        }

        let updated = self.app.db().end_period(&rec, Some(&session_id)).await?;
        note_signed_out(ctx, &rec);
        publish_period_closed(
            self.app.as_ref(),
            ctx,
            &updated.location_id,
            &updated,
            false,
        )
        .await;
        Ok(Period::new(updated))
    }
}

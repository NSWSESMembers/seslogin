//! What other systems are told after a write: kiosks over realtime, and the NITC export
//! queue.

use anyhow::{Context as _, Result};
use async_graphql::dataloader::DataLoader;
use async_graphql::{Context, ID};
use tracing::{debug, warn};

use super::PersonId;
use super::dataloader::DatabaseLoader;
use crate::app::{App, HasDb, HasQueues, HasRealtime};
use crate::auth::AuthInfo;
use crate::db::{self, NitcEventStore};
use crate::metrics::events;
use crate::queue::{self, Handler as _};
use crate::realtime::{self, Handler as _};

/// Enqueue a Phase 1 (period) NITC export for a mutated period.
///
/// `old_nitc_event_id` is the event the period was assigned to *before* this mutation (read
/// from the pre-update record). If set, we bump that event's version synchronously here.
/// Phase 2 (event_export) messages carry a 60s delay and are guarded only by the event
/// version, so without this bump an already-queued event_export could fire after this period
/// was mutated but before its Phase 1 reassignment runs — syncing an inconsistent snapshot to
/// SES. Bumping the version now makes any in-flight event_export for that event stale; Phase 1
/// will enqueue a fresh one reflecting the settled state.
pub(super) async fn enqueue_nitc_export<A: App + HasDb + HasQueues + Send + Sync>(
    app: &A,
    period_id: &str,
    old_nitc_event_id: Option<&str>,
) -> Result<()> {
    // The bump must not be best-effort: if it fails the in-flight event_export for this
    // event would not be invalidated, so an inconsistent snapshot could reach SES. Fail
    // the whole mutation so the caller retries rather than silently leaving the race open.
    if let Some(event_id) = old_nitc_event_id {
        app.db()
            .bump_nitc_event_version(event_id)
            .await
            .with_context(|| {
                format!(
                    "bumping NITC event {} version for mutated period {}",
                    event_id, period_id
                )
            })?;
    }
    match app.queues().enqueue_period_nitc_export(period_id).await {
        Ok(()) => {}
        // Expected on every period write where the queue is switched off (test).
        Err(e @ queue::Error::Disabled(_)) => {
            debug!("Skipping NITC export for period {}: {}", period_id, e);
        }
        Err(e) => {
            warn!(
                "Failed to enqueue NITC export for period {}: {}",
                period_id, e
            );
        }
    }
    Ok(())
}

/// Display name for a realtime event: the guest's own name, or "First Last"
/// for a member, loaded through the request `DataLoader` so this reuses
/// whatever load the response's own `person` field makes for the same
/// period rather than issuing a second read. A missing person (shouldn't
/// happen, but this must never fail the mutation over it) falls back to a
/// fixed placeholder.
pub(super) async fn realtime_display_name<A: App + HasDb + Send + Sync + 'static>(
    ctx: &Context<'_>,
    period: &db::Period,
) -> String {
    if let Some(guest_name) = &period.guest_name {
        return guest_name.clone();
    }
    let Some(person_id) = &period.person_id else {
        return "Unknown member".to_string();
    };
    let loader = ctx.data_unchecked::<DataLoader<DatabaseLoader<A>>>();
    match loader.load_one(PersonId(ID(person_id.clone()))).await {
        Ok(Some(Some(person))) => format!("{} {}", person.rec.first_name, person.rec.last_name),
        _ => "Unknown member".to_string(),
    }
}

/// Publish that a period was newly opened (member or guest sign-in). Best
/// effort, like `enqueue_nitc_export`: a failure is logged and never fails
/// the mutation. Runs inline, not spawned — the Lambda freezes background
/// tasks once the response is sent, so a spawned publish would just be
/// dropped mid-flight.
pub(super) async fn publish_period_opened<A: App + HasDb + HasRealtime + Send + Sync + 'static>(
    app: &A,
    ctx: &Context<'_>,
    location_id: &str,
    period: &db::Period,
) {
    let name = realtime_display_name::<A>(ctx, period).await;
    let event = realtime::PeriodOpened {
        period_id: period.id.clone(),
        version: period.version,
        name,
        guest: period.guest_name.is_some(),
        start_time: period.start_time,
    };
    if let Err(e) = app
        .realtime()
        .publish_period_opened(location_id, &event)
        .await
    {
        warn!(
            "Failed to publish realtime period.opened for period {}: {:#}",
            period.id, e
        );
    }
}

/// Publish that an open period was closed: a sign-out, an admin edit that
/// sets `end_time` on a still-open period, or a delete of a still-open
/// period (`deleted: true`). Best effort — see `publish_period_opened`.
pub(super) async fn publish_period_closed<A: App + HasDb + HasRealtime + Send + Sync + 'static>(
    app: &A,
    ctx: &Context<'_>,
    location_id: &str,
    period: &db::Period,
    deleted: bool,
) {
    let name = realtime_display_name::<A>(ctx, period).await;
    let event = realtime::PeriodClosed {
        period_id: period.id.clone(),
        version: period.version,
        name,
        guest: period.guest_name.is_some(),
        start_time: period.start_time,
        end_time: period.end_time,
        deleted,
    };
    if let Err(e) = app
        .realtime()
        .publish_period_closed(location_id, &event)
        .await
    {
        warn!(
            "Failed to publish realtime period.closed for period {}: {:#}",
            period.id, e
        );
    }
}

/// Who signed in or out, and how, for the metrics. `None` for a caller that can't.
fn attendance(
    ctx: &Context<'_>,
    location_id: &str,
    period: &db::Period,
) -> Option<events::Attendance> {
    let method = match ctx.data_opt::<AuthInfo>()? {
        AuthInfo::Session { .. } => events::Method::Kiosk,
        AuthInfo::Member { .. } => events::Method::Tally,
        AuthInfo::User { .. } => events::Method::Admin,
        AuthInfo::PeriodLink { .. } => events::Method::EditLink,
        AuthInfo::ApiToken { .. } => return None,
    };
    let guest = period.guest_name.is_some();
    Some(events::Attendance {
        location_id: location_id.to_owned(),
        method,
        kind: if guest {
            events::Kind::Guest
        } else {
            events::Kind::Member
        },
        // An admin closing someone's sign-in doesn't show that member using anything.
        person_id: period
            .person_id
            .clone()
            .filter(|_| method != events::Method::Admin),
    })
}

/// Count a sign-in towards the metrics.
pub(super) fn note_signed_in(ctx: &Context<'_>, period: &db::Period) {
    if let Some(attendance) = attendance(ctx, &period.location_id, period) {
        events::emit(events::Event::SignIn(attendance));
    }
}

/// Count an open sign-in having been closed towards the metrics: `period` as it was
/// before. Does nothing for one that was closed or deleted already, so that a kiosk's
/// retry or a later correction doesn't count again.
pub(super) fn note_signed_out(ctx: &Context<'_>, period: &db::Period) {
    if period.end_time.is_some() || period.deleted.is_some() {
        return;
    }
    if let Some(attendance) = attendance(ctx, &period.location_id, period) {
        events::emit(events::Event::SignOut(attendance));
    }
}

/// Tell a kiosk waiting on the enrollment screen that it has been enrolled
/// or reactivated (`enrollment.completed` on its per-key channel). Best
/// effort and inline, like `publish_period_opened`: a failure is logged and
/// never fails the mutation, and the kiosk's fallback check still finds out.
pub(super) async fn publish_enrollment_completed<A: App + HasRealtime + Send + Sync>(
    app: &A,
    fingerprint: &str,
    message_id: &str,
) {
    if let Err(e) = app
        .realtime()
        .publish_enrollment_completed(fingerprint, message_id)
        .await
    {
        warn!(
            "Failed to publish realtime enrollment.completed for key {}: {:#}",
            fingerprint, e
        );
    }
}

/// Tell a session's kiosk about an admin edit (`session.updated` on its session
/// channel), with the name and config it now has. Best effort, like
/// `publish_period_opened`: the kiosk's own poll still catches up.
pub(super) async fn publish_session_updated<A: App + HasRealtime + Send + Sync>(
    app: &A,
    session_id: &str,
    version: u64,
    name: &str,
    config: &serde_json::Map<String, serde_json::Value>,
) {
    let event = realtime::SessionUpdated {
        session_id: session_id.to_string(),
        version,
        name: name.to_string(),
        config: config.clone(),
    };
    // A config too big for one Ably message goes as a bare "refetch" instead.
    let fits = serde_json::to_string(&event)
        .is_ok_and(|data| data.len() <= realtime::MAX_SESSION_UPDATED_BYTES);
    if !fits {
        publish_session_changed(app, session_id, version).await;
        return;
    }
    if let Err(e) = app.realtime().publish_session_updated(&event).await {
        warn!(
            "Failed to publish realtime session.updated for session {}: {:#}",
            session_id, e
        );
    }
}

/// Tell a session's kiosk to refetch its session (`session.changed`): its key was
/// released to a newly enrolled session, or it was deleted. Best effort, like
/// `publish_period_opened`.
pub(super) async fn publish_session_changed<A: App + HasRealtime + Send + Sync>(
    app: &A,
    session_id: &str,
    version: u64,
) {
    let event = realtime::SessionChanged {
        session_id: session_id.to_string(),
        version,
    };
    if let Err(e) = app.realtime().publish_session_changed(&event).await {
        warn!(
            "Failed to publish realtime session.changed for session {}: {:#}",
            session_id, e
        );
    }
}

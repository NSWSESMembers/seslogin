//! Close sign-ins that were never signed out of.
//!
//! A period still open [`MAX_OPEN_S`] after it started is a forgotten sign-out, not
//! someone still at the unit. It is given a finish time [`ASSUMED_DURATION_S`] after its
//! start, what the kiosk's "Did you forget to sign out?" screen gives too, and a comment
//! saying so. It covers every unit, and guests.
//!
//! The category is left blank, since nobody said what they did, which also keeps the
//! period out of NITC exports. Nobody is emailed. An admin can correct it afterwards like
//! any other entry.
//!
//! Part of the daily [`crate::checker`] run. Each write is conditional on the period being
//! as it was read, so someone signing out, or being edited, at the same moment wins.

use tracing::{error, info, warn};

use crate::db::{self, Handler, Period, PeriodUpdateShape};
use crate::metrics::events;

/// How long a period may stay open.
pub const MAX_OPEN_S: u64 = 30 * 24 * 60 * 60;

/// How long a forgotten period is taken to have lasted.
pub const ASSUMED_DURATION_S: u64 = 60 * 60;

/// More than this due in one run closes none of them: that many at once suggests something
/// is wrong, such as sign-outs not being saved, and closing them can't easily be undone.
pub const MAX_PER_RUN: usize = 300;

pub const COMMENT: &str = "Closed automatically: no sign-out after 30 days.";

/// What one [`run`] found and did.
#[derive(Debug, Default)]
pub struct Summary {
    /// Open periods, including any that failed to hydrate.
    pub open: usize,
    /// Rows that failed to hydrate, and so were skipped.
    pub unreadable: usize,
    /// The periods due, oldest first. On a dry run, or over [`MAX_PER_RUN`], what would
    /// have been closed.
    pub due: Vec<Period>,
    /// How many of `due` were closed.
    pub closed: usize,
    /// Due, but signed out of, edited or deleted before the write.
    pub skipped_changed: usize,
    /// Due, but the write failed.
    pub failed: usize,
    /// Over [`MAX_PER_RUN`], so nothing was closed.
    pub refused: bool,
}

fn is_due(period: &Period, now: u64) -> bool {
    period.end_time.is_none()
        && period.deleted.is_none()
        && now.saturating_sub(period.start_time) >= MAX_OPEN_S
}

/// The comment to leave: ours, after any the period has.
fn comment(existing: Option<&str>) -> String {
    match existing.map(str::trim).filter(|c| !c.is_empty()) {
        Some(existing) => format!("{existing} ({COMMENT})"),
        None => COMMENT.to_string(),
    }
}

/// Close every period that is due. With `dry_run`, only find them.
///
/// Fails only if the open periods can't be listed. A row that can't be read, or a write
/// that fails, is logged and counted in the [`Summary`], and the run carries on.
pub async fn run(db: &impl Handler, now: u64, dry_run: bool) -> db::Result<Summary> {
    let mut summary = Summary::default();
    for row in db.list_open_periods().await? {
        summary.open += 1;
        match row {
            Ok(period) if is_due(&period, now) => summary.due.push(period),
            Ok(_) => {}
            Err(e) => {
                error!("Skipping unreadable open period: {e}");
                summary.unreadable += 1;
            }
        }
    }
    summary
        .due
        .sort_by(|a, b| (a.start_time, &a.id).cmp(&(b.start_time, &b.id)));

    if summary.due.len() > MAX_PER_RUN {
        error!(
            "{} periods are due to be closed, over the limit of {MAX_PER_RUN}: closing none",
            summary.due.len()
        );
        summary.refused = true;
        return Ok(summary);
    }

    for period in &summary.due {
        let days = now.saturating_sub(period.start_time) / 86_400;
        let (id, location_id) = (&period.id, &period.location_id);
        if dry_run {
            info!("Would close period {id} at location {location_id}, open for {days}d");
            continue;
        }
        let change = PeriodUpdateShape::AutoClose {
            end_time: period.start_time + ASSUMED_DURATION_S,
            comment: &comment(period.comment.as_deref()),
            expected_version: period.version,
        };
        match db.update_period(id, change).await {
            Ok(_) => {
                info!("Closed period {id} at location {location_id}, open for {days}d");
                events::emit(events::Event::SignOut(events::Attendance {
                    location_id: location_id.clone(),
                    method: events::Method::Auto,
                    kind: if period.guest_name.is_some() {
                        events::Kind::Guest
                    } else {
                        events::Kind::Member
                    },
                    // They didn't do it, so it isn't them being active.
                    person_id: None,
                }));
                summary.closed += 1;
            }
            Err(db::Error::Conflict(msg)) => {
                warn!("Left period {id} alone: {msg}");
                summary.skipped_changed += 1;
            }
            Err(e) => {
                error!("Failed to close period {id}: {e}");
                summary.failed += 1;
            }
        }
    }
    info!(
        "Period auto-close{}: open {}, due {}, closed {}, left alone {}, failed {}, unreadable {}",
        if dry_run { " (dry run)" } else { "" },
        summary.open,
        summary.due.len(),
        summary.closed,
        summary.skipped_changed,
        summary.failed,
        summary.unreadable,
    );
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_existing_comment_is_kept() {
        assert_eq!(comment(None), COMMENT);
        assert_eq!(comment(Some("  ")), COMMENT);
        assert_eq!(
            comment(Some("Delivering sandbags")),
            "Delivering sandbags (Closed automatically: no sign-out after 30 days.)"
        );
    }
}

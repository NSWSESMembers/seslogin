//! How many different members have signed in or out lately.
//!
//! Prometheus can't count people from a counter, so the `metric` table keeps when each
//! member last did, and the count over each window is made at scrape time. Whose rows
//! they are never leaves the database.

use std::collections::BTreeMap;

use anyhow::{Context as _, Result};

use super::exposition::{Exposition, Metric, labels};
use crate::db::{self, ListLocationsFilter, ListPeriodsPage, Period, PeriodCursor};

static ACTIVE_MEMBERS: Metric = Metric::gauge(
    "seslogin_active_members",
    "Different members who signed themselves in or out within `window` of now. Guests and what admins did for members don't count.",
);

const WINDOWS: &[(&str, u64)] = &[
    ("5m", 5 * 60),
    ("1h", 60 * 60),
    ("8h", 8 * 60 * 60),
    ("24h", 24 * 60 * 60),
    ("7d", 7 * 24 * 60 * 60),
    ("30d", LONGEST_WINDOW_S),
];

const LONGEST_WINDOW_S: u64 = 30 * 24 * 60 * 60;

/// Show the counts, given when each member was last active.
pub(super) fn show(last_active: &[u64], now: u64, out: &mut Exposition) {
    for (window, seconds) in WINDOWS {
        let since = now.saturating_sub(*seconds);
        let active = last_active.iter().filter(|at| **at > since).count();
        out.set(
            &ACTIVE_MEMBERS,
            labels(&[("window", window)]),
            active as f64,
        );
    }
}

/// When a period's member was last active, by its times. An end time can be edited to
/// anything, so one still to come counts as now.
fn last_active(period: &Period, now: u64) -> u64 {
    period.end_time.unwrap_or(0).max(period.start_time).min(now)
}

/// Record when members were active over the longest window from the periods already in the
/// database, so the counts are right from the start. Returns how many members that is.
///
/// Approximate: a period an admin entered looks the same as one from Tally. It never moves
/// a member's time back, so it is safe to run at any time.
pub async fn backfill<D: db::Handler>(db: &D, now: u64, dry_run: bool) -> Result<usize> {
    let range = (now.saturating_sub(LONGEST_WINDOW_S), now);
    let mut members: BTreeMap<String, u64> = BTreeMap::new();
    for location in db
        .list_locations(ListLocationsFilter::EnabledOnly)
        .await
        .context("listing locations")?
    {
        let mut after = None;
        loop {
            let page = ListPeriodsPage {
                after: after.take(),
                before: None,
                limit: 500,
                descending: false,
            };
            let periods = db
                .list_periods_for_location(&location.id, false, Some(range), None, page)
                .await
                .with_context(|| format!("listing periods at {}", location.id))?;
            for period in &periods {
                if let Some(person_id) = &period.person_id {
                    let at = members.entry(person_id.clone()).or_default();
                    *at = last_active(period, now).max(*at);
                }
            }
            let Some(last) = periods.last().filter(|_| periods.len() == 500) else {
                break;
            };
            after = Some(PeriodCursor {
                start_time: last.start_time,
                id: last.id.clone(),
            });
        }
    }
    if !dry_run {
        for (person_id, at) in &members {
            db.record_member_activity(person_id, *at)
                .await
                .context("recording a member's activity")?;
        }
    }
    Ok(members.len())
}

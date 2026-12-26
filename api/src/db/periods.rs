//! Attendance periods: the `period` table, one row per sign-in. The row type, the
//! write shapes and [`PeriodStore`], the slice of the database that stores them.

use super::{HasID, Result, ScanCursor, ScanPage};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeriodCursor {
    pub start_time: u64,
    pub id: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListPeriodsPage {
    pub after: Option<PeriodCursor>,
    pub before: Option<PeriodCursor>,
    pub limit: i32,
    pub descending: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Period {
    pub id: String,
    pub person_id: Option<String>,
    pub guest_name: Option<String>,
    /// Free-text comment on the period. Populated from the guest sign-in "reason"
    /// today, but intended for general use on any period.
    pub comment: Option<String>,
    pub location_id: String,
    pub category_id: Option<String>,
    pub start_time: u64,
    pub end_time: Option<u64>,
    pub signed_in_session_id: Option<String>,
    pub signed_out_session_id: Option<String>,
    pub version: u64,
    pub nitc_event_id: Option<String>,
    pub nitc_participant_id: Option<i64>,
    pub nitc_exported_version: Option<u64>,
    pub deleted: Option<u64>,
    pub created_at: Option<u64>,
    pub updated_at: Option<u64>,
}

impl HasID for Period {
    fn id(&self) -> &str {
        &self.id
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PeriodUpdateShape<'a> {
    Fields {
        person_id: &'a str,
        location_id: &'a str,
        category_id: &'a str,
        start_time: i64,
        end_time: i64,
        /// Three-state update for the free-text comment: `None` leaves the
        /// existing comment untouched, `Some(None)` clears it, and
        /// `Some(Some(_))` sets it.
        comment: Option<Option<&'a str>>,
    },
    TimeCategory {
        start_time: i64,
        end_time: i64,
        category_id: &'a str,
        signed_out_session_id: Option<&'a str>,
        /// Three-state update for the free-text comment: `None` leaves the
        /// existing comment untouched, `Some(None)` clears it, and
        /// `Some(Some(_))` sets it.
        comment: Option<Option<&'a str>>,
        /// When `Some`, the write only lands if the period is still at this version
        /// and still open; otherwise it fails with [`Error::Conflict`](super::Error::Conflict) and changes
        /// nothing. `None` (the admin edit pages, the kiosk) only requires the row to
        /// exist.
        expected_version: Option<u64>,
    },
    /// Admin edit of a guest period: name, times, and comment only. A guest
    /// period has no person and no category, so those are never touched here.
    Guest {
        guest_name: &'a str,
        start_time: i64,
        end_time: i64,
        /// Three-state update for the free-text comment: `None` leaves the
        /// existing comment untouched, `Some(None)` clears it, and
        /// `Some(Some(_))` sets it.
        comment: Option<Option<&'a str>>,
    },
    /// Close a period nobody signed out of ([`crate::period_auto_close`]), a member's or a
    /// guest's. Sets only these, so the category stays blank. Only lands if the period is
    /// still at this version and still open; otherwise it fails with
    /// [`Error::Conflict`](super::Error::Conflict) and changes nothing.
    AutoClose {
        end_time: u64,
        comment: &'a str,
        expected_version: u64,
    },
    Delete,
}

/// The `period` table: members' sign-ins and sign-outs. One of the domain traits
/// [`super::Handler`] is made of.
pub trait PeriodStore: Sync {
    fn list_periods_for_location(
        &self,
        location_id: &str,
        only_active: bool,
        timestamp_range: Option<(u64, u64)>,
        category_ids: Option<&[String]>,
        page: ListPeriodsPage,
    ) -> impl Future<Output = Result<Vec<Period>>> + Send;
    fn list_periods_for_person(
        &self,
        person_id: &str,
        location_id: Option<&str>,
        only_unfinished: Option<bool>,
        category_ids: Option<&[String]>,
        page: ListPeriodsPage,
    ) -> impl Future<Output = Result<Vec<Period>>> + Send;
    fn get_periods<T: AsRef<str> + Sync>(
        &self,
        ids: &[T],
    ) -> impl Future<Output = Result<Vec<Option<Period>>>> + Send;
    /// Ends the given period by setting its end_time to the current time
    fn end_period(
        &self,
        period: &Period,
        signed_out_session_id: Option<&str>,
    ) -> impl Future<Output = Result<Period>> + Send;
    /// Create a new open (not yet signed-out) period for the given person at the
    /// given location.
    ///
    /// `signed_in_session_id` is the originating kiosk; the scan flow always
    /// supplies it, but a record created by hand (the `cli period create-signin`
    /// test helper) may have none. `start_time` defaults to now — pass `Some` to
    /// backdate it, e.g. to exercise the kiosk "forgot to sign out" interstitial.
    fn start_period_for_person_location(
        &self,
        person_id: &str,
        location_id: &str,
        signed_in_session_id: Option<&str>,
        start_time: Option<u64>,
    ) -> impl Future<Output = Result<Period>> + Send;
    /// Create a new open guest period starting now at the given location.
    /// Writes no person_id attribute (sparse person GSI) and no category.
    fn start_guest_period(
        &self,
        location_id: &str,
        guest_name: &str,
        comment: Option<&str>,
        signed_in_session_id: &str,
    ) -> impl Future<Output = Result<Period>> + Send;
    fn create_period(
        &self,
        person_id: &str,
        location_id: &str,
        category_id: &str,
        start_time: u64,
        end_time: u64,
        comment: Option<&str>,
    ) -> impl Future<Output = Result<Period>> + Send;
    /// Returns the period's new `version` (post-increment), so callers that
    /// publish a realtime event for the mutation don't need a second read to
    /// learn it.
    fn update_period(
        &self,
        id: &str,
        change: PeriodUpdateShape<'_>,
    ) -> impl Future<Output = Result<u64>> + Send;
    /// Every open (not signed out), non-deleted period at every location: who is signed in
    /// now. Reads the sparse `location_open` index, which holds only these, so it costs
    /// what is open and not what the table holds. A row that can't be read is an `Err` in
    /// the list rather than failing it.
    fn list_open_periods(&self) -> impl Future<Output = Result<Vec<Result<Period>>>> + Send;
    fn scan_periods(
        &self,
        cursor: Option<ScanCursor>,
        limit: i32,
    ) -> impl Future<Output = Result<ScanPage<Period>>> + Send;
    /// Atomically increment period.version and return the new value, to trigger NITC re-export.
    fn bump_period_version(&self, period_id: &str) -> impl Future<Output = Result<u64>> + Send;
}

/// Page size for [`open_period_at`]: well above how many people a unit normally has
/// signed in at once, so one call covers it.
const OPEN_PERIOD_PAGE: i32 = 100;

/// The person's newest open period at `location_id`, if they are signed in there.
/// Periods open at other units are ignored.
///
/// Reads the unit's open periods rather than the person's own, so the cost depends on
/// how many people are signed in there and not on how long the person's history is. It
/// follows every page: stopping early would report someone signed in as signed out, and
/// sign them in twice.
pub async fn open_period_at(
    db: &impl PeriodStore,
    person_id: &str,
    location_id: &str,
) -> Result<Option<Period>> {
    let mut after = None;
    loop {
        let page = ListPeriodsPage {
            after,
            before: None,
            limit: OPEN_PERIOD_PAGE,
            descending: true,
        };
        let batch = db
            .list_periods_for_location(location_id, true, None, None, page)
            .await?;
        // A short page is the last one.
        after = (batch.len() >= OPEN_PERIOD_PAGE as usize)
            .then(|| batch.last())
            .flatten()
            .map(|p| PeriodCursor {
                start_time: p.start_time,
                id: p.id.clone(),
            });
        let found = batch.into_iter().find(|p| {
            p.person_id.as_deref() == Some(person_id) && p.end_time.is_none() && p.deleted.is_none()
        });
        if found.is_some() || after.is_none() {
            return Ok(found);
        }
    }
}

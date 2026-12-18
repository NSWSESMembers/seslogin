//! NITC events: the `nitc_event` table, one row per unit, NITC group and day, and the
//! bookkeeping on `period` rows that tracks their export to Beacon. The row type and
//! [`NitcEventStore`], the slice of the database that stores them.

use chrono::NaiveDate;

use super::{HasID, Result, ScanCursor, ScanPage};

#[derive(Clone, Debug, PartialEq)]
pub struct NitcEvent {
    pub id: String,
    pub location_id: String,
    pub nitc_group_id: String,
    pub event_date: NaiveDate,
    pub ses_api_nitc_id: Option<i64>,
    pub version: u64,
    pub synced_version: Option<u64>,
    pub created_at: Option<u64>,
    pub updated_at: Option<u64>,
}

impl HasID for NitcEvent {
    fn id(&self) -> &str {
        &self.id
    }
}

/// The `nitc_event` table, and the NITC export bookkeeping on `period` rows. One of the domain
/// traits [`super::Handler`] is made of.
pub trait NitcEventStore: Sync {
    /// Read-only lookup of the nitc_events rows for (location, nitc_group, date).
    ///
    /// There should be at most one such row; callers that need a single value can
    /// use [`at_most_one`](super::at_most_one) to collapse the result and surface an integrity error
    /// when duplicates exist. The CLI lists all rows so the duplicate situation
    /// can be inspected when it arises.
    fn list_nitc_events_for_day(
        &self,
        location_id: &str,
        nitc_group_id: &str,
        date: NaiveDate,
    ) -> impl Future<Output = Result<Vec<NitcEvent>>> + Send;
    /// Get or create the nitc_events row for (location, nitc_group, date).
    /// Creates with ses_api_nitc_id=NULL; the SES API call happens later in Phase 2.
    fn get_or_create_nitc_event_for_day(
        &self,
        location_id: &str,
        nitc_group_id: &str,
        date: NaiveDate,
    ) -> impl Future<Output = Result<NitcEvent>> + Send;
    fn get_nitc_event_by_id(
        &self,
        id: &str,
    ) -> impl Future<Output = Result<Option<NitcEvent>>> + Send;
    /// Batch-fetch NITC events. Results are positionally aligned with `ids`, so a
    /// `None` names exactly which requested event is missing.
    fn get_nitc_events_by_ids<T: AsRef<str> + Sync>(
        &self,
        ids: &[T],
    ) -> impl Future<Output = Result<Vec<Option<NitcEvent>>>> + Send;
    /// Every NITC event at a location, across all groups and dates.
    ///
    /// `location_id-topic_date-index` is hash-keyed on `location_id`, so this is the
    /// same index [`NitcEventStore::list_nitc_events_for_day`] uses, queried without the sort
    /// key. It is the only way to enumerate the `nitc_event` table — otherwise events
    /// are reachable only by following `Period.nitc_event_id`.
    fn list_nitc_events_for_location(
        &self,
        location_id: &str,
    ) -> impl Future<Output = Result<Vec<NitcEvent>>> + Send;
    /// Reaches events whose `location_id` is missing or malformed, which
    /// `list_nitc_events_for_location` cannot.
    fn scan_nitc_events(
        &self,
        cursor: Option<ScanCursor>,
        limit: i32,
    ) -> impl Future<Output = Result<ScanPage<NitcEvent>>> + Send;
    /// Atomically increment nitc_event.version and return the new value.
    fn bump_nitc_event_version(&self, event_id: &str) -> impl Future<Output = Result<u64>> + Send;
    /// Set period.nitc_event_id and clear nitc_participant_id.
    fn set_period_nitc_event(
        &self,
        period_id: &str,
        event_id: &str,
    ) -> impl Future<Output = Result<()>> + Send;
    /// Return IDs of all periods (including deleted ones with a participant) assigned to an event.
    fn list_period_ids_for_nitc_event(
        &self,
        event_id: &str,
    ) -> impl Future<Output = Result<Vec<String>>> + Send;
    /// Store the SES API ID after creating the event in SES.
    fn set_nitc_event_ses_id(
        &self,
        event_id: &str,
        ses_api_nitc_id: i64,
    ) -> impl Future<Output = Result<()>> + Send;
    fn set_period_nitc_exported_version(
        &self,
        period_id: &str,
        synced_version: u64,
    ) -> impl Future<Output = Result<()>> + Send;
    fn update_period_nitc_exported(
        &self,
        period_id: &str,
        nitc_event_id: &str,
        nitc_participant_id: i64,
        synced_version: u64,
    ) -> impl Future<Output = Result<()>> + Send;
    fn clear_period_nitc_participant(
        &self,
        period_id: &str,
        synced_version: u64,
    ) -> impl Future<Output = Result<()>> + Send;
    /// Mark the event as exported at the given version.
    fn mark_nitc_event_synced(
        &self,
        event_id: &str,
        synced_version: u64,
    ) -> impl Future<Output = Result<()>> + Send;
}

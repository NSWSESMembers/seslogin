//! [`db::NitcEventStore`] for [`AuditingHandler`].

use crate::db;

use super::AuditingHandler;

impl<D: db::Handler> db::NitcEventStore for AuditingHandler<D> {
    async fn list_nitc_events_for_day(
        &self,
        location_id: &str,
        nitc_group_id: &str,
        date: chrono::NaiveDate,
    ) -> db::Result<Vec<db::NitcEvent>> {
        self.inner
            .list_nitc_events_for_day(location_id, nitc_group_id, date)
            .await
    }
    async fn get_or_create_nitc_event_for_day(
        &self,
        location_id: &str,
        nitc_group_id: &str,
        date: chrono::NaiveDate,
    ) -> db::Result<db::NitcEvent> {
        self.inner
            .get_or_create_nitc_event_for_day(location_id, nitc_group_id, date)
            .await
    }
    async fn get_nitc_event_by_id(&self, id: &str) -> db::Result<Option<db::NitcEvent>> {
        self.inner.get_nitc_event_by_id(id).await
    }
    async fn get_nitc_events_by_ids<T: AsRef<str> + Sync>(
        &self,
        ids: &[T],
    ) -> db::Result<Vec<Option<db::NitcEvent>>> {
        self.inner.get_nitc_events_by_ids(ids).await
    }
    async fn list_nitc_events_for_location(
        &self,
        location_id: &str,
    ) -> db::Result<Vec<db::NitcEvent>> {
        self.inner.list_nitc_events_for_location(location_id).await
    }
    async fn scan_nitc_events(
        &self,
        cursor: Option<db::ScanCursor>,
        limit: i32,
    ) -> db::Result<db::ScanPage<db::NitcEvent>> {
        self.inner.scan_nitc_events(cursor, limit).await
    }
    async fn bump_nitc_event_version(&self, event_id: &str) -> db::Result<u64> {
        self.inner.bump_nitc_event_version(event_id).await
    }
    async fn set_period_nitc_event(&self, period_id: &str, event_id: &str) -> db::Result<()> {
        self.inner.set_period_nitc_event(period_id, event_id).await
    }
    async fn list_period_ids_for_nitc_event(&self, event_id: &str) -> db::Result<Vec<String>> {
        self.inner.list_period_ids_for_nitc_event(event_id).await
    }
    async fn set_nitc_event_ses_id(&self, event_id: &str, ses_api_nitc_id: i64) -> db::Result<()> {
        self.inner
            .set_nitc_event_ses_id(event_id, ses_api_nitc_id)
            .await
    }
    async fn set_period_nitc_exported_version(
        &self,
        period_id: &str,
        synced_version: u64,
    ) -> db::Result<()> {
        self.inner
            .set_period_nitc_exported_version(period_id, synced_version)
            .await
    }
    async fn update_period_nitc_exported(
        &self,
        period_id: &str,
        nitc_event_id: &str,
        nitc_participant_id: i64,
        synced_version: u64,
    ) -> db::Result<()> {
        self.inner
            .update_period_nitc_exported(
                period_id,
                nitc_event_id,
                nitc_participant_id,
                synced_version,
            )
            .await
    }
    async fn clear_period_nitc_participant(
        &self,
        period_id: &str,
        synced_version: u64,
    ) -> db::Result<()> {
        self.inner
            .clear_period_nitc_participant(period_id, synced_version)
            .await
    }
    async fn mark_nitc_event_synced(&self, event_id: &str, synced_version: u64) -> db::Result<()> {
        self.inner
            .mark_nitc_event_synced(event_id, synced_version)
            .await
    }
}

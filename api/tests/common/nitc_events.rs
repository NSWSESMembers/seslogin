//! [`FakeDb`]'s NITC events.

use seslogin::db;

use super::{FakeDb, unsupported};

impl FakeDb {
    fn with_period(&self, id: &str, change: impl FnOnce(&mut db::Period)) -> db::Result<()> {
        let mut periods = self.periods.lock().unwrap();
        let period = periods
            .get_mut(id)
            .ok_or_else(|| db::Error::NotFound(id.to_string()))?;
        change(period);
        Ok(())
    }
}

impl db::NitcEventStore for FakeDb {
    async fn list_nitc_events_for_day(
        &self,
        _location_id: &str,
        _nitc_group_id: &str,
        _date: chrono::NaiveDate,
    ) -> db::Result<Vec<db::NitcEvent>> {
        unsupported()
    }
    async fn get_or_create_nitc_event_for_day(
        &self,
        location_id: &str,
        nitc_group_id: &str,
        date: chrono::NaiveDate,
    ) -> db::Result<db::NitcEvent> {
        let id = format!("{location_id}/{nitc_group_id}/{date}");
        let mut events = self.nitc_events.lock().unwrap();
        let event = events.entry(id.clone()).or_insert_with(|| db::NitcEvent {
            id,
            location_id: location_id.to_string(),
            nitc_group_id: nitc_group_id.to_string(),
            event_date: date,
            ses_api_nitc_id: None,
            version: 1,
            synced_version: None,
            created_at: Some(0),
            updated_at: Some(0),
        });
        Ok(event.clone())
    }
    async fn get_nitc_event_by_id(&self, _id: &str) -> db::Result<Option<db::NitcEvent>> {
        unsupported()
    }
    async fn get_nitc_events_by_ids<T: AsRef<str> + Sync>(
        &self,
        _ids: &[T],
    ) -> db::Result<Vec<Option<db::NitcEvent>>> {
        unsupported()
    }
    async fn list_nitc_events_for_location(
        &self,
        _location_id: &str,
    ) -> db::Result<Vec<db::NitcEvent>> {
        unsupported()
    }
    async fn scan_nitc_events(
        &self,
        _cursor: Option<db::ScanCursor>,
        _limit: i32,
    ) -> db::Result<db::ScanPage<db::NitcEvent>> {
        unsupported()
    }
    async fn bump_nitc_event_version(&self, event_id: &str) -> db::Result<u64> {
        let mut events = self.nitc_events.lock().unwrap();
        let event = events
            .get_mut(event_id)
            .ok_or_else(|| db::Error::NotFound(event_id.to_string()))?;
        event.version += 1;
        Ok(event.version)
    }
    async fn set_period_nitc_event(&self, period_id: &str, event_id: &str) -> db::Result<()> {
        self.with_period(period_id, |period| {
            period.nitc_event_id = Some(event_id.to_string());
            period.nitc_participant_id = None;
        })
    }
    async fn list_period_ids_for_nitc_event(&self, _event_id: &str) -> db::Result<Vec<String>> {
        unsupported()
    }
    async fn set_nitc_event_ses_id(
        &self,
        _event_id: &str,
        _ses_api_nitc_id: i64,
    ) -> db::Result<()> {
        unsupported()
    }
    async fn set_period_nitc_exported_version(
        &self,
        period_id: &str,
        synced_version: u64,
    ) -> db::Result<()> {
        self.with_period(period_id, |period| {
            period.nitc_exported_version = Some(synced_version);
        })
    }
    async fn update_period_nitc_exported(
        &self,
        _period_id: &str,
        _nitc_event_id: &str,
        _nitc_participant_id: i64,
        _synced_version: u64,
    ) -> db::Result<()> {
        unsupported()
    }
    async fn clear_period_nitc_participant(
        &self,
        period_id: &str,
        synced_version: u64,
    ) -> db::Result<()> {
        self.with_period(period_id, |period| {
            period.nitc_event_id = None;
            period.nitc_participant_id = None;
            period.nitc_exported_version = Some(synced_version);
        })
    }
    async fn mark_nitc_event_synced(
        &self,
        _event_id: &str,
        _synced_version: u64,
    ) -> db::Result<()> {
        unsupported()
    }
}

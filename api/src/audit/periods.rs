//! [`db::PeriodStore`] for [`AuditingHandler`].

use crate::db::{self, AuditAction, AuditEntityType, Period};

use super::{
    AuditingHandler, Recorded, period_end_changes, period_update_changes, period_update_locations,
};

impl<D: db::Handler> db::PeriodStore for AuditingHandler<D> {
    async fn create_period(
        &self,
        person_id: &str,
        location_id: &str,
        category_id: &str,
        start_time: u64,
        end_time: u64,
        comment: Option<&str>,
    ) -> db::Result<Period> {
        let period = self
            .inner
            .create_period(
                person_id,
                location_id,
                category_id,
                start_time,
                end_time,
                comment,
            )
            .await?;
        self.record_period_create(&period).await;
        Ok(period)
    }
    async fn start_period_for_person_location(
        &self,
        person_id: &str,
        location_id: &str,
        signed_in_session_id: Option<&str>,
        start_time: Option<u64>,
    ) -> db::Result<Period> {
        let period = self
            .inner
            .start_period_for_person_location(
                person_id,
                location_id,
                signed_in_session_id,
                start_time,
            )
            .await?;
        self.record_period_create(&period).await;
        Ok(period)
    }
    async fn start_guest_period(
        &self,
        location_id: &str,
        guest_name: &str,
        comment: Option<&str>,
        signed_in_session_id: &str,
    ) -> db::Result<Period> {
        let period = self
            .inner
            .start_guest_period(location_id, guest_name, comment, signed_in_session_id)
            .await?;
        self.record_period_create(&period).await;
        Ok(period)
    }
    async fn end_period(
        &self,
        period: &Period,
        signed_out_session_id: Option<&str>,
    ) -> db::Result<Period> {
        let ended = self.inner.end_period(period, signed_out_session_id).await?;
        let label = self
            .period_label(ended.person_id.as_deref(), ended.guest_name.as_deref())
            .await;
        self.record(Recorded {
            entity_type: AuditEntityType::Period,
            entity_id: &ended.id,
            action: AuditAction::Update,
            label,
            location_ids: vec![ended.location_id.clone()],
            changes: period_end_changes(period, &ended),
        })
        .await;
        Ok(ended)
    }
    async fn update_period(&self, id: &str, change: db::PeriodUpdateShape<'_>) -> db::Result<u64> {
        let before = self.before_period(id).await;
        let (action, changes) =
            period_update_changes(before.as_ref(), &change, crate::clock::now_sec());
        let location_ids = period_update_locations(before.as_ref(), &change);
        // Name the period after whoever it belongs to once the write has landed.
        let person_id = match &change {
            db::PeriodUpdateShape::Fields { person_id, .. } => Some(person_id.to_string()),
            _ => before.as_ref().and_then(|p| p.person_id.clone()),
        };
        let guest_name = match &change {
            db::PeriodUpdateShape::Guest { guest_name, .. } => Some(guest_name.to_string()),
            _ => before.as_ref().and_then(|p| p.guest_name.clone()),
        };
        let version = self.inner.update_period(id, change).await?;
        let label = self
            .period_label(person_id.as_deref(), guest_name.as_deref())
            .await;
        self.record(Recorded {
            entity_type: AuditEntityType::Period,
            entity_id: id,
            action,
            label,
            location_ids,
            changes,
        })
        .await;
        Ok(version)
    }
    async fn list_periods_for_location(
        &self,
        location_id: &str,
        only_active: bool,
        timestamp_range: Option<(u64, u64)>,
        category_ids: Option<&[String]>,
        page: db::ListPeriodsPage,
    ) -> db::Result<Vec<Period>> {
        self.inner
            .list_periods_for_location(
                location_id,
                only_active,
                timestamp_range,
                category_ids,
                page,
            )
            .await
    }
    async fn list_periods_for_person(
        &self,
        person_id: &str,
        location_id: Option<&str>,
        only_unfinished: Option<bool>,
        category_ids: Option<&[String]>,
        page: db::ListPeriodsPage,
    ) -> db::Result<Vec<Period>> {
        self.inner
            .list_periods_for_person(person_id, location_id, only_unfinished, category_ids, page)
            .await
    }
    async fn get_periods<T: AsRef<str> + Sync>(
        &self,
        ids: &[T],
    ) -> db::Result<Vec<Option<Period>>> {
        self.inner.get_periods(ids).await
    }
    async fn scan_periods(
        &self,
        cursor: Option<db::ScanCursor>,
        limit: i32,
    ) -> db::Result<db::ScanPage<Period>> {
        self.inner.scan_periods(cursor, limit).await
    }
    async fn bump_period_version(&self, period_id: &str) -> db::Result<u64> {
        self.inner.bump_period_version(period_id).await
    }
}

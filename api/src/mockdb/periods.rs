use crate::db::{self, Period};

use super::Handler;

impl db::PeriodStore for Handler {
    async fn list_periods_for_location(
        &self,
        _location_id: &str,
        _only_active: bool,
        _timestamp_range: Option<(u64, u64)>,
        _category_ids: Option<&[String]>,
        _page: db::ListPeriodsPage,
    ) -> db::Result<Vec<Period>> {
        Self::unsupported()
    }
    async fn list_periods_for_person(
        &self,
        _person_id: &str,
        _location_id: Option<&str>,
        _only_unfinished: Option<bool>,
        _category_ids: Option<&[String]>,
        _page: db::ListPeriodsPage,
    ) -> db::Result<Vec<Period>> {
        Self::unsupported()
    }
    async fn get_periods<T: AsRef<str> + Sync>(
        &self,
        _ids: &[T],
    ) -> db::Result<Vec<Option<Period>>> {
        Self::unsupported()
    }
    async fn end_period(
        &self,
        _period: &Period,
        _signed_out_session_id: Option<&str>,
    ) -> db::Result<Period> {
        Self::unsupported()
    }
    async fn start_period_for_person_location(
        &self,
        _person_id: &str,
        _location_id: &str,
        _signed_in_session_id: Option<&str>,
        _start_time: Option<u64>,
    ) -> db::Result<Period> {
        Self::unsupported()
    }
    async fn start_guest_period(
        &self,
        _location_id: &str,
        _guest_name: &str,
        _comment: Option<&str>,
        _signed_in_session_id: &str,
    ) -> db::Result<Period> {
        Self::unsupported()
    }
    async fn create_period(
        &self,
        _person_id: &str,
        _location_id: &str,
        _category_id: &str,
        _start_time: u64,
        _end_time: u64,
        _comment: Option<&str>,
    ) -> db::Result<Period> {
        Self::unsupported()
    }
    async fn update_period(
        &self,
        _id: &str,
        _change: db::PeriodUpdateShape<'_>,
    ) -> db::Result<u64> {
        Self::unsupported()
    }
    async fn list_open_periods(&self) -> db::Result<Vec<db::Result<Period>>> {
        Self::unsupported()
    }
    async fn scan_periods(
        &self,
        _cursor: Option<db::ScanCursor>,
        _limit: i32,
    ) -> db::Result<db::ScanPage<Period>> {
        Self::unsupported()
    }
    async fn bump_period_version(&self, _period_id: &str) -> db::Result<u64> {
        Self::unsupported()
    }
}

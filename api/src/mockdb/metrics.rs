use crate::db;

use super::Handler;

impl db::MetricStore for Handler {
    async fn add_metrics(
        &self,
        _token: &str,
        _increments: &[db::MetricIncrement],
        _at: u64,
    ) -> db::Result<()> {
        Self::unsupported()
    }

    async fn record_member_activity(&self, _person_id: &str, _at: u64) -> db::Result<()> {
        Self::unsupported()
    }

    async fn read_metrics(&self) -> db::Result<db::MetricTable> {
        Self::unsupported()
    }
}

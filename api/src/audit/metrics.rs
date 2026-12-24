//! [`db::MetricStore`] for [`AuditingHandler`]. Nothing here is audited: counts of what
//! happened, not business data.

use crate::db;

use super::AuditingHandler;

impl<D: db::Handler> db::MetricStore for AuditingHandler<D> {
    async fn add_metrics(
        &self,
        token: &str,
        increments: &[db::MetricIncrement],
        at: u64,
    ) -> db::Result<()> {
        self.inner.add_metrics(token, increments, at).await
    }

    async fn record_member_activity(&self, person_id: &str, at: u64) -> db::Result<()> {
        self.inner.record_member_activity(person_id, at).await
    }

    async fn read_metrics(&self) -> db::Result<db::MetricTable> {
        self.inner.read_metrics().await
    }
}

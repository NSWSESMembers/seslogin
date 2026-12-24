//! [`FakeDb`]'s metric series.

use seslogin::db;

use super::FakeDb;

impl db::MetricStore for FakeDb {
    async fn add_metrics(
        &self,
        token: &str,
        increments: &[db::MetricIncrement],
        at: u64,
    ) -> db::Result<()> {
        let mut store = self.metrics.lock().unwrap();
        if !store.tokens.insert(token.to_string()) {
            return Ok(());
        }
        for increment in increments {
            let row = store
                .series
                .entry((increment.metric.clone(), increment.labels.clone()))
                .or_insert_with(|| db::MetricRow {
                    metric: increment.metric.clone(),
                    labels: increment.labels.clone(),
                    values: Default::default(),
                    last_event_at: at,
                });
            for (name, value) in &increment.values {
                *row.values.entry(name.clone()).or_default() += value;
            }
            row.last_event_at = at;
        }
        Ok(())
    }

    async fn record_member_activity(&self, person_id: &str, at: u64) -> db::Result<()> {
        let mut store = self.metrics.lock().unwrap();
        let last = store.members.entry(person_id.to_string()).or_default();
        *last = at.max(*last);
        Ok(())
    }

    async fn read_metrics(&self) -> db::Result<db::MetricTable> {
        let store = self.metrics.lock().unwrap();
        Ok(db::MetricTable {
            series: store.series.values().cloned().map(Ok).collect(),
            members_last_active: store.members.values().copied().collect(),
        })
    }
}

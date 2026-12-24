//! Prometheus counters: the `metric` table, one row per series. The row types and
//! [`MetricStore`], the slice of the database that stores them.
//!
//! A Lambda's memory doesn't outlive it, so the totals Prometheus reads are kept here:
//! [`crate::metrics::ingest`] adds to them and [`crate::metrics::stored`] shows them.

use std::collections::BTreeMap;

use super::Result;

/// Numbers by name: a counter has one, a histogram one per bucket and a sum. What they
/// are called is up to [`crate::metrics`].
pub type MetricValues = BTreeMap<String, f64>;

/// An amount to add to one series.
#[derive(Clone, Debug, PartialEq)]
pub struct MetricIncrement {
    pub metric: String,
    pub labels: BTreeMap<String, String>,
    pub values: MetricValues,
}

/// One series' totals.
#[derive(Clone, Debug, PartialEq)]
pub struct MetricRow {
    pub metric: String,
    pub labels: BTreeMap<String, String>,
    pub values: MetricValues,
    /// When the newest event counted here happened, as Unix seconds.
    pub last_event_at: u64,
}

/// Everything the `metric` table holds.
#[derive(Debug, Default)]
pub struct MetricTable {
    /// A row that can't be read is an `Err` in the list rather than failing it.
    pub series: Vec<Result<MetricRow>>,
}

/// The `metric` table. One of the domain traits [`super::Handler`] is made of.
pub trait MetricStore: Sync {
    /// Add a batch of increments, whose newest event was at `at`, once: repeating the
    /// call with the same `token` and arguments within 10 minutes adds nothing more.
    /// `token` is at most 32 characters. A series appears with its first increment, and
    /// is dropped after 90 days without one.
    ///
    /// A failed call may have added part of the batch; repeating it adds the rest.
    fn add_metrics(
        &self,
        token: &str,
        increments: &[MetricIncrement],
        at: u64,
    ) -> impl Future<Output = Result<()>> + Send;

    fn read_metrics(&self) -> impl Future<Output = Result<MetricTable>> + Send;
}

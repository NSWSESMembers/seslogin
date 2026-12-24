//! The `metric` table: hydration and [`db::MetricStore`].

use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

use anyhow::{Context as _, anyhow};
use aws_sdk_dynamodb::error::SdkError;
use aws_sdk_dynamodb::operation::transact_write_items::TransactWriteItemsError;
use aws_sdk_dynamodb::types::{AttributeValue, ReturnConsumedCapacity, TransactWriteItem, Update};

use crate::db::{self, Error, MetricIncrement, MetricRow};

use super::{
    CapKind, Handler, HydrationError, Item, hydrate_items_lenient, record_capacity, sdk_err_msg,
};

/// A value named `sum` is the attribute `n_sum`, so it can't clash with the others.
const VALUE_PREFIX: &str = "n_";

/// How long a series is kept after its last increment.
const SERIES_TTL_S: u64 = 90 * 24 * 60 * 60;

/// How long a member's row is kept after they were last active: a day more than the
/// longest window counted.
const MEMBER_TTL_S: u64 = 31 * 24 * 60 * 60;

const MEMBER_ID_PREFIX: &str = "member#";

/// The most writes DynamoDB takes in one transaction.
const MAX_TRANSACTION_ITEMS: usize = 100;

/// Two batches adding to the same series at once cancel one of the transactions. This
/// many attempts, at the backoff below, spans about 6 seconds.
const MAX_ATTEMPTS: u32 = 8;

fn backoff(attempt: u32) -> Duration {
    let full = 50 << attempt.min(5);
    Duration::from_millis(full / 2 + rand::random_range(0..=full / 2))
}

fn is_transient(e: &SdkError<TransactWriteItemsError>) -> bool {
    let SdkError::ServiceError(se) = e else {
        return false;
    };
    match se.err() {
        TransactWriteItemsError::TransactionCanceledException(cancelled) => {
            cancelled.cancellation_reasons().iter().any(|r| {
                matches!(
                    r.code(),
                    Some(
                        "TransactionConflict" | "ThrottlingError" | "ProvisionedThroughputExceeded"
                    )
                )
            })
        }
        TransactWriteItemsError::TransactionInProgressException(_) => true,
        _ => false,
    }
}

/// One series' primary key: its name and labels, whose order is fixed.
fn series_id(metric: &str, labels_json: &str) -> String {
    format!("series#{metric}#{labels_json}")
}

fn labels_json(labels: &BTreeMap<String, String>) -> db::Result<String> {
    serde_json::to_string(labels)
        .map_err(|e| Error::TypeConversion(format!("metric labels serialize: {e}")))
}

impl TryInto<MetricRow> for Item {
    type Error = HydrationError;
    fn try_into(self) -> Result<MetricRow, Self::Error> {
        let labels = self
            .string_field("labels")?
            .ok_or_else(|| anyhow!("Metric missing labels"))?;
        let mut values = BTreeMap::new();
        for field in self.0.keys() {
            if let Some(name) = field.strip_prefix(VALUE_PREFIX)
                && let Some(value) = self.f64_field(field)?
            {
                values.insert(name.to_owned(), value);
            }
        }
        Ok(MetricRow {
            metric: self
                .string_field("metric")?
                .ok_or_else(|| anyhow!("Metric missing metric"))?,
            labels: serde_json::from_str(&labels).context("Metric has bad labels")?,
            values,
            last_event_at: self
                .i64_field("last_event_at")?
                .ok_or_else(|| anyhow!("Metric missing last_event_at"))?
                as u64,
        })
    }
}

impl Handler {
    fn add_metric_item(
        &self,
        increment: &MetricIncrement,
        at: u64,
    ) -> db::Result<TransactWriteItem> {
        let labels = labels_json(&increment.labels)?;
        let mut adds = Vec::with_capacity(increment.values.len());
        let mut update = Update::builder()
            .table_name(self.table_name("metric"))
            .key(
                "id",
                AttributeValue::S(series_id(&increment.metric, &labels)),
            )
            .expression_attribute_values(":metric", AttributeValue::S(increment.metric.clone()))
            .expression_attribute_values(":labels", AttributeValue::S(labels))
            .expression_attribute_values(":at", AttributeValue::N(at.to_string()))
            // From the event's time, not now: a retry must send exactly the same request.
            .expression_attribute_values(
                ":expires_at",
                AttributeValue::N((at + SERIES_TTL_S).to_string()),
            );
        // Value names hold dots (`le_0.5`), so they go through placeholders.
        for (i, (name, value)) in increment.values.iter().enumerate() {
            adds.push(format!("#n{i} :n{i}"));
            update = update
                .expression_attribute_names(format!("#n{i}"), format!("{VALUE_PREFIX}{name}"))
                .expression_attribute_values(
                    format!(":n{i}"),
                    AttributeValue::N(value.to_string()),
                );
        }
        let update = update
            .update_expression(format!(
                "SET metric = :metric, labels = :labels, last_event_at = :at, \
                 expires_at = :expires_at ADD {}",
                adds.join(", ")
            ))
            .build()
            .map_err(|e| Error::Infrastructure(e.to_string()))?;
        Ok(TransactWriteItem::builder().update(update).build())
    }
}

impl db::MetricStore for Handler {
    async fn add_metrics(
        &self,
        token: &str,
        increments: &[MetricIncrement],
        at: u64,
    ) -> db::Result<()> {
        if self.read_only {
            return Err(db::Error::MutationDisabled);
        }
        for (i, chunk) in increments.chunks(MAX_TRANSACTION_ITEMS).enumerate() {
            let items = chunk
                .iter()
                .map(|increment| self.add_metric_item(increment, at))
                .collect::<db::Result<Vec<_>>>()?;
            let mut attempt = 0;
            loop {
                let result = self
                    .client
                    .transact_write_items()
                    // What makes a repeated batch add nothing: DynamoDB remembers the
                    // token for 10 minutes.
                    .client_request_token(format!("{token}-{i}"))
                    .set_transact_items(Some(items.clone()))
                    .return_consumed_capacity(ReturnConsumedCapacity::Total)
                    .send()
                    .await;
                match result {
                    Ok(resp) => {
                        for capacity in resp.consumed_capacity() {
                            record_capacity("add_metrics", Some(capacity), CapKind::Write);
                        }
                        break;
                    }
                    Err(e) if is_transient(&e) && attempt + 1 < MAX_ATTEMPTS => {
                        tokio::time::sleep(backoff(attempt)).await;
                        attempt += 1;
                    }
                    Err(e) => return Err(Error::Infrastructure(sdk_err_msg(e))),
                }
            }
        }
        Ok(())
    }

    async fn record_member_activity(&self, person_id: &str, at: u64) -> db::Result<()> {
        if self.read_only {
            return Err(db::Error::MutationDisabled);
        }
        let result = self
            .client
            .update_item()
            .table_name(self.table_name("metric"))
            .key(
                "id",
                AttributeValue::S(format!("{MEMBER_ID_PREFIX}{person_id}")),
            )
            .update_expression("SET last_active_at = :at, expires_at = :expires_at")
            .condition_expression("attribute_not_exists(id) OR last_active_at < :at")
            .expression_attribute_values(":at", AttributeValue::N(at.to_string()))
            .expression_attribute_values(
                ":expires_at",
                AttributeValue::N((at + MEMBER_TTL_S).to_string()),
            )
            .return_consumed_capacity(ReturnConsumedCapacity::Total)
            .send()
            .await;
        match result {
            Ok(resp) => {
                record_capacity(
                    "record_member_activity",
                    resp.consumed_capacity(),
                    CapKind::Write,
                );
                Ok(())
            }
            // Already known to have been active since.
            Err(SdkError::ServiceError(se)) if se.err().is_conditional_check_failed_exception() => {
                Ok(())
            }
            Err(e) => Err(Error::Infrastructure(sdk_err_msg(e))),
        }
    }

    async fn read_metrics(&self) -> db::Result<db::MetricTable> {
        let mut table = db::MetricTable::default();
        let mut exclusive_start_key: Option<HashMap<String, AttributeValue>> = None;
        loop {
            let resp = self
                .client
                .scan()
                .table_name(self.table_name("metric"))
                .set_exclusive_start_key(exclusive_start_key.take())
                .return_consumed_capacity(ReturnConsumedCapacity::Total)
                .send()
                .await
                .map_err(|e| Error::Infrastructure(sdk_err_msg(e)))?;
            record_capacity("read_metrics", resp.consumed_capacity(), CapKind::Read);
            let (members, series): (Vec<_>, Vec<_>) = resp
                .items
                .unwrap_or_default()
                .into_iter()
                .partition(|item| {
                    item.get("id")
                        .and_then(|id| id.as_s().ok())
                        .is_some_and(|id| id.starts_with(MEMBER_ID_PREFIX))
                });
            for member in members {
                let last_active_at = Item(member)
                    .i64_field("last_active_at")
                    .map_err(HydrationError::from)?;
                table
                    .members_last_active
                    .extend(last_active_at.map(|at| at as u64));
            }
            table.series.extend(
                hydrate_items_lenient(Some(series))
                    .into_iter()
                    .map(|row| row.map_err(db::Error::from)),
            );
            exclusive_start_key = resp.last_evaluated_key;
            if exclusive_start_key.is_none() {
                return Ok(table);
            }
        }
    }
}

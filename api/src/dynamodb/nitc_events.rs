//! The `nitc_event` table and the period export bookkeeping: hydration and
//! [`db::NitcEventStore`].

use anyhow::anyhow;
use aws_sdk_dynamodb::error::SdkError;
use aws_sdk_dynamodb::types::{AttributeValue, ReturnConsumedCapacity, ReturnValue};

use crate::db::{self, Error};
use crate::request_metrics::DdbCallKind as CapKind;

use super::{
    Handler, HydrationError, Item, map_update_err, query_all, query_all_items, record_capacity,
    sdk_err_msg,
};

impl TryInto<db::NitcEvent> for Item {
    type Error = HydrationError;
    fn try_into(self) -> Result<db::NitcEvent, Self::Error> {
        let nitc_group_id = self
            .string_field("nitc_group_id")?
            .ok_or_else(|| anyhow!("NitcEvent missing nitc_group_id"))?;
        let event_date_str = self
            .string_field("event_date")?
            .ok_or_else(|| anyhow!("NitcEvent missing event_date"))?;
        let event_date = chrono::NaiveDate::parse_from_str(&event_date_str, "%Y-%m-%d")
            .map_err(|e| anyhow!("NitcEvent invalid event_date: {}", e))?;
        Ok(db::NitcEvent {
            id: self.id()?,
            location_id: self
                .string_field("location_id")?
                .ok_or_else(|| anyhow!("NitcEvent missing location_id"))?,
            nitc_group_id,
            event_date,
            ses_api_nitc_id: self.i64_field("ses_api_nitc_id")?,
            version: self.i64_field("v")?.unwrap_or(1) as u64,
            synced_version: self.i64_field("synced_version")?.map(|i| i as u64),
            created_at: self.i64_field("created_at")?.map(|i| i as u64),
            updated_at: self.i64_field("updated_at")?.map(|i| i as u64),
        })
    }
}

/// Format the composite sort key for the nitc_event GSI:
/// "{nitc_group_id}#{event_date}" e.g. "42#2026-05-01"
pub(super) fn topic_date_key(nitc_group_id: &str, date: chrono::NaiveDate) -> String {
    format!("{}#{}", nitc_group_id, date.format("%Y-%m-%d"))
}

/// Deterministic primary key for a nitc_event, derived from its dedup tuple:
/// "{location_id}#{nitc_group_id}#{event_date}" e.g. "loc7#42#2026-05-01".
/// Using a deterministic id lets `get_or_create_nitc_event_for_day` create with a
/// conditional put so concurrent callers collide on the base-table PK (which is
/// strongly consistent) rather than racing the eventually-consistent GSI. Cannot
/// collide with the 12-char nanoid ids used elsewhere because it contains '#'.
pub(super) fn nitc_event_key(
    location_id: &str,
    nitc_group_id: &str,
    date: chrono::NaiveDate,
) -> String {
    format!("{}#{}", location_id, topic_date_key(nitc_group_id, date))
}

impl db::NitcEventStore for Handler {
    async fn list_nitc_events_for_day(
        &self,
        location_id: &str,
        nitc_group_id: &str,
        date: chrono::NaiveDate,
    ) -> db::Result<Vec<db::NitcEvent>> {
        query_all("list_nitc_events_for_day", || {
            self.client
                .query()
                .table_name(self.table_name("nitc_event"))
                .index_name("location_id-topic_date-index")
                .key_condition_expression("location_id = :loc AND topic_date = :td")
                .expression_attribute_values(":loc", AttributeValue::S(location_id.to_string()))
                .expression_attribute_values(
                    ":td",
                    AttributeValue::S(topic_date_key(nitc_group_id, date)),
                )
        })
        .await
    }
    async fn get_or_create_nitc_event_for_day(
        &self,
        location_id: &str,
        nitc_group_id: &str,
        date: chrono::NaiveDate,
    ) -> db::Result<db::NitcEvent> {
        if self.read_only {
            return Err(db::Error::MutationDisabled);
        }
        // Every nitc_event row uses the deterministic id (see nitc_event_key), so we can
        // look it up directly by primary key — a strongly-consistent read — rather than
        // querying the eventually-consistent GSI. The conditional put below closes the
        // create race: concurrent callers compute the same id and collide on the PK.
        let id = nitc_event_key(location_id, nitc_group_id, date);
        if let Some(existing) = self.get_nitc_event_by_id(&id).await? {
            return Ok(existing);
        }

        let now = crate::clock::now_sec();
        let date_str = date.format("%Y-%m-%d").to_string();
        let resp = self
            .client
            .put_item()
            .table_name(self.table_name("nitc_event"))
            .condition_expression("attribute_not_exists(id)")
            .item("id", AttributeValue::S(id.clone()))
            .item("location_id", AttributeValue::S(location_id.to_string()))
            .item(
                "nitc_group_id",
                AttributeValue::S(nitc_group_id.to_string()),
            )
            .item("event_date", AttributeValue::S(date_str))
            .item(
                "topic_date",
                AttributeValue::S(topic_date_key(nitc_group_id, date)),
            )
            .item("v", AttributeValue::N("1".to_string()))
            .item("created_at", AttributeValue::N(now.to_string()))
            .item("updated_at", AttributeValue::N(now.to_string()))
            .return_consumed_capacity(ReturnConsumedCapacity::Total)
            .send()
            .await;

        let resp = match resp {
            Ok(resp) => resp,
            Err(e) => {
                // A concurrent caller won the race and created the same deterministic id.
                // Read it back by id (strongly consistent) and return the winner.
                if let SdkError::ServiceError(ref se) = e
                    && se.err().is_conditional_check_failed_exception()
                {
                    return self.get_nitc_event_by_id(&id).await?.ok_or_else(|| {
                        db::Error::Infrastructure(format!(
                            "nitc_event {} vanished after conditional-put conflict",
                            id
                        ))
                    });
                }
                return Err(Error::Infrastructure(sdk_err_msg(e)));
            }
        };
        record_capacity(
            "create_nitc_event",
            resp.consumed_capacity(),
            CapKind::Write,
        );

        Ok(db::NitcEvent {
            id,
            location_id: location_id.to_string(),
            nitc_group_id: nitc_group_id.to_string(),
            event_date: date,
            ses_api_nitc_id: None,
            version: 1,
            synced_version: None,
            created_at: Some(now),
            updated_at: Some(now),
        })
    }
    async fn get_nitc_event_by_id(&self, id: &str) -> db::Result<Option<db::NitcEvent>> {
        let resp = self
            .client
            .get_item()
            .table_name(self.table_name("nitc_event"))
            .key("id", AttributeValue::S(id.to_string()))
            // get_or_create_nitc_event_for_day reads back the row that won a create race.
            .consistent_read(true)
            .return_consumed_capacity(ReturnConsumedCapacity::Total)
            .send()
            .await
            .map_err(|e| Error::Infrastructure(sdk_err_msg(e)))?;
        record_capacity(
            "get_nitc_event_by_id",
            resp.consumed_capacity(),
            CapKind::Read,
        );
        resp.item
            .map(|i| Item(i).try_into())
            .transpose()
            .map_err(db::Error::from)
    }
    async fn get_nitc_events_by_ids<T: AsRef<str> + Sync>(
        &self,
        ids: &[T],
    ) -> db::Result<Vec<Option<db::NitcEvent>>> {
        // Uses the shared batch getter like every other `get_*s`, which also brings
        // chunking at 100 — a longer list previously raised a ValidationException — and
        // the UnprocessedKeys retry.
        self.get_records("nitc_event", ids).await
    }
    async fn scan_nitc_events(
        &self,
        cursor: Option<db::ScanCursor>,
        limit: i32,
    ) -> db::Result<db::ScanPage<db::NitcEvent>> {
        self.scan_page("scan_nitc_events", "nitc_event", cursor, limit)
            .await
    }
    async fn list_nitc_events_for_location(
        &self,
        location_id: &str,
    ) -> db::Result<Vec<db::NitcEvent>> {
        query_all("list_nitc_events_for_location", || {
            self.client
                .query()
                .table_name(self.table_name("nitc_event"))
                .index_name("location_id-topic_date-index")
                .key_condition_expression("location_id = :loc")
                .expression_attribute_values(":loc", AttributeValue::S(location_id.to_string()))
        })
        .await
    }
    async fn bump_nitc_event_version(&self, event_id: &str) -> db::Result<u64> {
        if self.read_only {
            return Err(db::Error::MutationDisabled);
        }
        let resp = self
            .client
            .update_item()
            .table_name(self.table_name("nitc_event"))
            .key("id", AttributeValue::S(event_id.to_string()))
            .update_expression("ADD v :one")
            .expression_attribute_values(":one", AttributeValue::N("1".to_string()))
            .return_values(ReturnValue::AllNew)
            .return_consumed_capacity(ReturnConsumedCapacity::Total)
            .send()
            .await
            .map_err(|e| Error::Infrastructure(sdk_err_msg(e)))?;
        record_capacity(
            "bump_nitc_event_version",
            resp.consumed_capacity(),
            CapKind::Write,
        );
        resp.attributes
            .as_ref()
            .and_then(|a| a.get("v"))
            .and_then(|v| v.as_n().ok())
            .and_then(|n| n.parse::<u64>().ok())
            .ok_or_else(|| Error::Infrastructure("Missing version in bump response".to_string()))
    }
    async fn set_period_nitc_event(&self, period_id: &str, event_id: &str) -> db::Result<()> {
        if self.read_only {
            return Err(db::Error::MutationDisabled);
        }
        let resp = self
            .client
            .update_item()
            .table_name(self.table_name("period"))
            .key("id", AttributeValue::S(period_id.to_string()))
            .condition_expression("attribute_exists(id)")
            .update_expression("SET nitc_event_id = :event_id REMOVE nitc_participant_id")
            .expression_attribute_values(":event_id", AttributeValue::S(event_id.to_string()))
            .return_consumed_capacity(ReturnConsumedCapacity::Total)
            .send()
            .await
            .map_err(|e| map_update_err(e, format!("Period {}", period_id)))?;
        record_capacity(
            "set_period_nitc_event",
            resp.consumed_capacity(),
            CapKind::Write,
        );
        Ok(())
    }
    async fn list_period_ids_for_nitc_event(&self, event_id: &str) -> db::Result<Vec<String>> {
        let items = query_all_items("list_period_ids_for_nitc_event", || {
            self.client
                .query()
                .table_name(self.table_name("period"))
                .index_name("nitc_event_id-index")
                .key_condition_expression("nitc_event_id = :eid")
                .filter_expression(
                    "attribute_not_exists(deleted) OR deleted = :false OR attribute_exists(nitc_participant_id)",
                )
                .expression_attribute_values(":eid", AttributeValue::S(event_id.to_string()))
                .expression_attribute_values(":false", AttributeValue::N("0".to_string()))
        })
        .await?;

        Ok(items
            .into_iter()
            .filter_map(|mut item| item.remove("id").and_then(|v| v.as_s().ok().cloned()))
            .collect())
    }
    async fn set_nitc_event_ses_id(&self, event_id: &str, ses_api_nitc_id: i64) -> db::Result<()> {
        if self.read_only {
            return Err(db::Error::MutationDisabled);
        }
        let resp = self
            .client
            .update_item()
            .table_name(self.table_name("nitc_event"))
            .key("id", AttributeValue::S(event_id.to_string()))
            .condition_expression("attribute_exists(id)")
            .update_expression("SET ses_api_nitc_id = :ses_id")
            .expression_attribute_values(":ses_id", AttributeValue::N(ses_api_nitc_id.to_string()))
            .return_consumed_capacity(ReturnConsumedCapacity::Total)
            .send()
            .await
            .map_err(|e| map_update_err(e, format!("NitcEvent {}", event_id)))?;
        record_capacity(
            "set_nitc_event_ses_id",
            resp.consumed_capacity(),
            CapKind::Write,
        );
        Ok(())
    }
    async fn set_period_nitc_exported_version(
        &self,
        period_id: &str,
        synced_version: u64,
    ) -> db::Result<()> {
        if self.read_only {
            return Err(db::Error::MutationDisabled);
        }
        let resp = self
            .client
            .update_item()
            .table_name(self.table_name("period"))
            .key("id", AttributeValue::S(period_id.to_string()))
            .condition_expression("attribute_exists(id)")
            .update_expression("SET nitc_exported_version = :v")
            .expression_attribute_values(":v", AttributeValue::N(synced_version.to_string()))
            .return_consumed_capacity(ReturnConsumedCapacity::Total)
            .send()
            .await
            .map_err(|e| map_update_err(e, format!("Period {}", period_id)))?;
        record_capacity(
            "set_period_nitc_exported_version",
            resp.consumed_capacity(),
            CapKind::Write,
        );
        Ok(())
    }
    async fn update_period_nitc_exported(
        &self,
        period_id: &str,
        nitc_event_id: &str,
        nitc_participant_id: i64,
        synced_version: u64,
    ) -> db::Result<()> {
        if self.read_only {
            return Err(db::Error::MutationDisabled);
        }
        let resp = self.client
            .update_item()
            .table_name(self.table_name("period"))
            .key("id", AttributeValue::S(period_id.to_string()))
            .update_expression(
                "SET nitc_event_id = :event_id, nitc_participant_id = :participant_id, nitc_exported_version = :v",
            )
            .expression_attribute_values(
                ":event_id",
                AttributeValue::S(nitc_event_id.to_string()),
            )
            .expression_attribute_values(
                ":participant_id",
                AttributeValue::N(nitc_participant_id.to_string()),
            )
            .expression_attribute_values(":v", AttributeValue::N(synced_version.to_string()))
            .return_consumed_capacity(ReturnConsumedCapacity::Total)
            .send()
            .await
            .map_err(|e| Error::Infrastructure(sdk_err_msg(e)))?;
        record_capacity(
            "update_period_nitc_exported",
            resp.consumed_capacity(),
            CapKind::Write,
        );
        Ok(())
    }
    async fn clear_period_nitc_participant(
        &self,
        period_id: &str,
        synced_version: u64,
    ) -> db::Result<()> {
        if self.read_only {
            return Err(db::Error::MutationDisabled);
        }
        let resp = self
            .client
            .update_item()
            .table_name(self.table_name("period"))
            .key("id", AttributeValue::S(period_id.to_string()))
            .condition_expression("attribute_exists(id)")
            .update_expression(
                "REMOVE nitc_participant_id, nitc_event_id SET nitc_exported_version = :v",
            )
            .expression_attribute_values(":v", AttributeValue::N(synced_version.to_string()))
            .return_consumed_capacity(ReturnConsumedCapacity::Total)
            .send()
            .await
            .map_err(|e| map_update_err(e, format!("Period {}", period_id)))?;
        record_capacity(
            "clear_period_nitc_participant",
            resp.consumed_capacity(),
            CapKind::Write,
        );
        Ok(())
    }
    async fn mark_nitc_event_synced(&self, event_id: &str, synced_version: u64) -> db::Result<()> {
        if self.read_only {
            return Err(db::Error::MutationDisabled);
        }
        let resp = self
            .client
            .update_item()
            .table_name(self.table_name("nitc_event"))
            .key("id", AttributeValue::S(event_id.to_string()))
            .condition_expression("attribute_exists(id)")
            .update_expression("SET synced_version = :v")
            .expression_attribute_values(":v", AttributeValue::N(synced_version.to_string()))
            .return_consumed_capacity(ReturnConsumedCapacity::Total)
            .send()
            .await
            .map_err(|e| map_update_err(e, format!("NitcEvent {}", event_id)))?;
        record_capacity(
            "mark_nitc_event_synced",
            resp.consumed_capacity(),
            CapKind::Write,
        );
        Ok(())
    }
}

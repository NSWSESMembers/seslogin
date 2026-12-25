//! The `period` table: hydration and [`db::PeriodStore`].

use std::collections::HashMap;

use anyhow::anyhow;
use aws_sdk_dynamodb::types::{AttributeValue, ReturnConsumedCapacity, ReturnValue};

use crate::db::{self, Error, Period, new_id};
use crate::request_metrics::DdbCallKind as CapKind;

use super::{
    Handler, HydrationError, Item, hydrate_items, hydrate_items_lenient,
    is_conditional_check_failed, map_update_err, page_scan_direction, parse_new_version,
    record_capacity, sdk_err_msg,
};

impl TryInto<Period> for Item {
    type Error = HydrationError;
    fn try_into(self) -> Result<Period, Self::Error> {
        Ok(Period {
            id: self.id()?,
            person_id: self.string_field("person_id")?,
            guest_name: self.string_field("guest_name")?,
            comment: self.string_field("comment")?,
            location_id: self
                .string_field("location_id")?
                .ok_or_else(|| anyhow!("Period missing location_id"))?,
            category_id: self.string_field("category_id")?,
            start_time: self
                .i64_field("start_time")?
                .ok_or_else(|| anyhow!("Period missing start_time"))?
                as u64,
            end_time: self.i64_field("end_time")?.map(|i| i as u64),
            signed_in_session_id: self.string_field("signed_in_session_id")?,
            signed_out_session_id: self.string_field("signed_out_session_id")?,
            version: self.i64_field("v")?.unwrap_or(1) as u64,
            nitc_event_id: self.string_field("nitc_event_id")?,
            nitc_participant_id: self.i64_field("nitc_participant_id")?,
            nitc_exported_version: self.i64_field("nitc_exported_version")?.map(|i| i as u64),
            deleted: self
                .i64_field("deleted")?
                .map(|i| i as u64)
                .filter(|&i| i != 0),
            created_at: self.i64_field("created_at")?.map(|i| i as u64),
            updated_at: self.i64_field("updated_at")?.map(|i| i as u64),
        })
    }
}

impl db::PeriodStore for Handler {
    async fn list_periods_for_location(
        &self,
        location_id: &str,
        only_active: bool,
        timestamp_range: Option<(u64, u64)>,
        category_ids: Option<&[String]>,
        page: db::ListPeriodsPage,
    ) -> db::Result<Vec<Period>> {
        // An explicit-but-empty category filter can never match anything.
        if category_ids == Some(&[]) {
            return Ok(Vec::new());
        }

        let fetch_limit = page.limit as usize;
        let (scan_forward, reverse_output) =
            page_scan_direction(page.after.is_some(), page.before.is_some(), page.descending);

        // Sparse indexes: location_open contains only open non-deleted periods;
        // location_live contains all non-deleted periods. No filter expression needed
        // beyond the optional category filter below.
        let (index_name, location_key_attr) = if only_active {
            ("location_open-start_time-index", "location_open")
        } else {
            ("location_live-start_time-index", "location_live")
        };

        // Key condition and its attribute values — cloned into each loop iteration.
        let key_condition_with_range =
            format!("{location_key_attr} = :location_id AND start_time BETWEEN :lo AND :hi");
        let key_condition_simple = format!("{location_key_attr} = :location_id");
        let (key_condition, key_attrs): (&str, Vec<(&str, AttributeValue)>) =
            if let Some((lo, hi)) = timestamp_range {
                (
                    key_condition_with_range.as_str(),
                    vec![
                        (":location_id", AttributeValue::S(location_id.to_string())),
                        (":lo", AttributeValue::N(lo.to_string())),
                        (":hi", AttributeValue::N(hi.to_string())),
                    ],
                )
            } else {
                (
                    key_condition_simple.as_str(),
                    vec![(":location_id", AttributeValue::S(location_id.to_string()))],
                )
            };

        // Optional category filter, same IN-clause-chunked-and-OR'd pattern as
        // list_periods_for_person: category_id is a plain attribute on the period
        // item, not a key, so it's applied as a FilterExpression rather than via
        // the index above.
        let category_placeholders: Vec<String> = category_ids
            .map(|ids| (0..ids.len()).map(|i| format!(":category{i}")).collect())
            .unwrap_or_default();
        let filter_expr: Option<String> = if category_placeholders.is_empty() {
            None
        } else {
            let clauses: Vec<String> = category_placeholders
                .chunks(100)
                .map(|chunk| format!("category_id IN ({})", chunk.join(", ")))
                .collect();
            Some(clauses.join(" OR "))
        };

        // Initial ExclusiveStartKey from the caller's cursor.
        // Must include the table hash key (id) and both GSI keys (location attr + start_time).
        let mut exclusive_start_key: Option<HashMap<String, AttributeValue>> =
            page.after.as_ref().or(page.before.as_ref()).map(|c| {
                HashMap::from([
                    ("id".to_string(), AttributeValue::S(c.id.clone())),
                    (
                        location_key_attr.to_string(),
                        AttributeValue::S(location_id.to_string()),
                    ),
                    (
                        "start_time".to_string(),
                        AttributeValue::N(c.start_time.to_string()),
                    ),
                ])
            });

        let mut periods: Vec<Period> = Vec::new();

        loop {
            let mut builder = self
                .client
                .query()
                .table_name(self.table_name("period"))
                .index_name(index_name)
                .key_condition_expression(key_condition)
                .limit(page.limit)
                .scan_index_forward(scan_forward)
                .return_consumed_capacity(ReturnConsumedCapacity::Total);
            for (k, v) in &key_attrs {
                builder = builder.expression_attribute_values(*k, v.clone());
            }
            if let Some(ref expr) = filter_expr {
                builder = builder.filter_expression(expr.clone());
                if let Some(ids) = category_ids {
                    for (placeholder, id) in category_placeholders.iter().zip(ids) {
                        builder = builder.expression_attribute_values(
                            placeholder,
                            AttributeValue::S(id.clone()),
                        );
                    }
                }
            }
            if let Some(esk) = exclusive_start_key.take() {
                builder = builder.set_exclusive_start_key(Some(esk));
            }

            let resp = builder
                .send()
                .await
                .map_err(|e| Error::Infrastructure(sdk_err_msg(e)))?;
            record_capacity(
                "list_periods_for_location",
                resp.consumed_capacity(),
                CapKind::Read,
            );
            periods.extend(hydrate_items::<Period>(resp.items)?);
            exclusive_start_key = resp.last_evaluated_key;

            if periods.len() >= fetch_limit || exclusive_start_key.is_none() {
                break;
            }
        }

        if reverse_output {
            periods.reverse();
        }
        Ok(periods)
    }
    async fn list_periods_for_person(
        &self,
        person_id: &str,
        location_id: Option<&str>,
        only_unfinished: Option<bool>,
        category_ids: Option<&[String]>,
        page: db::ListPeriodsPage,
    ) -> db::Result<Vec<Period>> {
        // An explicit-but-empty category filter can never match anything.
        if category_ids == Some(&[]) {
            return Ok(Vec::new());
        }

        let fetch_limit = page.limit as usize;
        let (scan_forward, reverse_output) =
            page_scan_direction(page.after.is_some(), page.before.is_some(), page.descending);

        // Build filter expression and optional extra attribute values.
        let mut filter_parts =
            vec!["(attribute_not_exists(deleted) OR deleted = :zero)".to_string()];
        if location_id.is_some() {
            filter_parts.push("location_id = :location_id".to_string());
        }
        if only_unfinished == Some(true) {
            filter_parts.push("attribute_not_exists(end_time)".to_string());
        }
        let category_placeholders: Vec<String> = category_ids
            .map(|ids| (0..ids.len()).map(|i| format!(":category{i}")).collect())
            .unwrap_or_default();
        if !category_placeholders.is_empty() {
            // DynamoDB rejects an IN operand list over 100 items, and a location can have
            // more categories than that (a "select all" filter easily exceeds it) — split
            // into multiple IN clauses, OR'd together, each within the limit.
            let clauses: Vec<String> = category_placeholders
                .chunks(100)
                .map(|chunk| format!("category_id IN ({})", chunk.join(", ")))
                .collect();
            filter_parts.push(format!("({})", clauses.join(" OR ")));
        }
        let filter_expr = filter_parts.join(" AND ");
        let location_attr: Option<AttributeValue> =
            location_id.map(|id| AttributeValue::S(id.to_string()));

        // Initial ExclusiveStartKey from the caller's cursor.
        let mut exclusive_start_key: Option<HashMap<String, AttributeValue>> =
            page.after.as_ref().or(page.before.as_ref()).map(|c| {
                HashMap::from([
                    ("id".to_string(), AttributeValue::S(c.id.clone())),
                    (
                        "person_id".to_string(),
                        AttributeValue::S(person_id.to_string()),
                    ),
                    (
                        "start_time".to_string(),
                        AttributeValue::N(c.start_time.to_string()),
                    ),
                ])
            });

        let mut periods: Vec<Period> = Vec::new();

        loop {
            let mut builder = self
                .client
                .query()
                .table_name(self.table_name("period"))
                .index_name("person_id-start_time-index")
                .key_condition_expression("person_id = :person_id")
                .expression_attribute_values(":person_id", AttributeValue::S(person_id.to_string()))
                .filter_expression(filter_expr.clone())
                .expression_attribute_values(":zero", AttributeValue::N("0".to_string()))
                .limit(page.limit)
                .scan_index_forward(scan_forward)
                .return_consumed_capacity(ReturnConsumedCapacity::Total);
            if let Some(ref v) = location_attr {
                builder = builder.expression_attribute_values(":location_id", v.clone());
            }
            if let Some(ids) = category_ids {
                for (placeholder, id) in category_placeholders.iter().zip(ids) {
                    builder = builder
                        .expression_attribute_values(placeholder, AttributeValue::S(id.clone()));
                }
            }
            if let Some(esk) = exclusive_start_key.take() {
                builder = builder.set_exclusive_start_key(Some(esk));
            }

            let resp = builder
                .send()
                .await
                .map_err(|e| Error::Infrastructure(sdk_err_msg(e)))?;
            record_capacity(
                "list_periods_for_person",
                resp.consumed_capacity(),
                CapKind::Read,
            );
            periods.extend(hydrate_items::<Period>(resp.items)?);
            exclusive_start_key = resp.last_evaluated_key;

            if periods.len() >= fetch_limit || exclusive_start_key.is_none() {
                break;
            }
        }

        if reverse_output {
            periods.reverse();
        }
        Ok(periods)
    }
    async fn get_periods<T: AsRef<str> + Sync>(
        &self,
        ids: &[T],
    ) -> db::Result<Vec<Option<Period>>> {
        self.get_records("period", ids).await
    }
    async fn end_period(
        &self,
        period: &Period,
        signed_out_session_id: Option<&str>,
    ) -> db::Result<Period> {
        if self.read_only {
            return Err(db::Error::MutationDisabled);
        }
        let unix_time = crate::clock::now_sec();

        let update_expression = if signed_out_session_id.is_some() {
            "SET end_time = :end_time, updated_at = :updated_at, signed_out_session_id = :sess REMOVE location_open ADD v :one"
        } else {
            "SET end_time = :end_time, updated_at = :updated_at REMOVE location_open ADD v :one"
        };

        let mut req = self
            .client
            .update_item()
            .table_name(self.table_name("period"))
            .key("id", AttributeValue::S(period.id.to_string()))
            .update_expression(update_expression)
            // Fail cleanly on a double sign-out (two kiosks) instead of rewriting end_time.
            .condition_expression("attribute_exists(id) AND attribute_not_exists(end_time)")
            .expression_attribute_values(":end_time", AttributeValue::N(unix_time.to_string()))
            .expression_attribute_values(":updated_at", AttributeValue::N(unix_time.to_string()))
            .expression_attribute_values(":one", AttributeValue::N("1".to_string()));
        if let Some(sess) = signed_out_session_id {
            req = req.expression_attribute_values(":sess", AttributeValue::S(sess.to_string()));
        }

        let resp = req
            .return_values(ReturnValue::UpdatedNew)
            .return_consumed_capacity(ReturnConsumedCapacity::Total)
            .send()
            .await
            .map_err(|e| {
                map_update_err(
                    e,
                    format!("Period {} not found or already ended", period.id),
                )
            })?;
        record_capacity("end_period", resp.consumed_capacity(), CapKind::Write);

        let mut updated = period.clone();
        updated.end_time = Some(unix_time);
        updated.updated_at = Some(unix_time);
        if let Some(sess) = signed_out_session_id {
            updated.signed_out_session_id = Some(sess.to_string());
        }
        // `v` was stale here (the pre-update value on the caller's clone) before
        // `ReturnValue::UpdatedNew` started reporting the post-increment one.
        updated.version = parse_new_version(&resp)?;
        Ok(updated)
    }
    async fn start_period_for_person_location(
        &self,
        person_id: &str,
        location_id: &str,
        signed_in_session_id: Option<&str>,
        start_time: Option<u64>,
    ) -> db::Result<Period> {
        if self.read_only {
            return Err(db::Error::MutationDisabled);
        }
        let id = new_id();
        let now = crate::clock::now_sec();
        // The record is created now; only the attendance start_time is backdated.
        let start_time = start_time.unwrap_or(now);

        let mut req = self
            .client
            .put_item()
            .table_name(self.table_name("period"))
            .item("id", AttributeValue::S(id.clone()))
            .item("person_id", AttributeValue::S(person_id.to_string()))
            .item("location_id", AttributeValue::S(location_id.to_string()))
            .item("start_time", AttributeValue::N(start_time.to_string()))
            .item("location_open", AttributeValue::S(location_id.to_string()))
            .item("location_live", AttributeValue::S(location_id.to_string()))
            .item("v", AttributeValue::N("1".to_string()))
            .item("created_at", AttributeValue::N(now.to_string()))
            .item("updated_at", AttributeValue::N(now.to_string()));
        // Omit the attribute entirely when there's no originating kiosk — never write Null.
        if let Some(session_id) = signed_in_session_id {
            req = req.item(
                "signed_in_session_id",
                AttributeValue::S(session_id.to_string()),
            );
        }

        let resp = req
            .return_consumed_capacity(ReturnConsumedCapacity::Total)
            .send()
            .await
            .map_err(|e| Error::Infrastructure(sdk_err_msg(e)))?;
        record_capacity(
            "start_period_for_person_location",
            resp.consumed_capacity(),
            CapKind::Write,
        );

        Ok(Period {
            id,
            person_id: Some(person_id.to_string()),
            guest_name: None,
            comment: None,
            location_id: location_id.to_string(),
            category_id: None,
            start_time,
            end_time: None,
            signed_in_session_id: signed_in_session_id.map(str::to_string),
            signed_out_session_id: None,
            version: 1,
            nitc_event_id: None,
            nitc_participant_id: None,
            nitc_exported_version: None,
            deleted: None,
            created_at: Some(now),
            updated_at: Some(now),
        })
    }
    async fn start_guest_period(
        &self,
        location_id: &str,
        guest_name: &str,
        comment: Option<&str>,
        signed_in_session_id: &str,
    ) -> db::Result<Period> {
        if self.read_only {
            return Err(db::Error::MutationDisabled);
        }
        let id = new_id();
        let unix_time = crate::clock::now_sec();

        // Trim the comment on save; an empty (or whitespace-only) comment is
        // omitted entirely rather than stored — never write a blank/Null value.
        let comment = comment.map(str::trim).filter(|c| !c.is_empty());

        let mut req = self
            .client
            .put_item()
            .table_name(self.table_name("period"))
            .item("id", AttributeValue::S(id.clone()))
            // Deliberately no `person_id`: its absence keeps guests out of the
            // sparse person GSI and thus out of all per-person views.
            .item("location_id", AttributeValue::S(location_id.to_string()))
            .item("start_time", AttributeValue::N(unix_time.to_string()))
            .item(
                "signed_in_session_id",
                AttributeValue::S(signed_in_session_id.to_string()),
            )
            .item("location_open", AttributeValue::S(location_id.to_string()))
            .item("location_live", AttributeValue::S(location_id.to_string()))
            .item("v", AttributeValue::N("1".to_string()))
            .item("created_at", AttributeValue::N(unix_time.to_string()))
            .item("updated_at", AttributeValue::N(unix_time.to_string()))
            .item("guest_name", AttributeValue::S(guest_name.to_string()));
        // Omit the comment attribute entirely when absent — never write Null.
        if let Some(comment) = comment {
            req = req.item("comment", AttributeValue::S(comment.to_string()));
        }

        let resp = req
            .return_consumed_capacity(ReturnConsumedCapacity::Total)
            .send()
            .await
            .map_err(|e| Error::Infrastructure(sdk_err_msg(e)))?;
        record_capacity(
            "start_guest_period",
            resp.consumed_capacity(),
            CapKind::Write,
        );

        Ok(Period {
            id,
            person_id: None,
            guest_name: Some(guest_name.to_string()),
            comment: comment.map(|c| c.to_string()),
            location_id: location_id.to_string(),
            category_id: None,
            start_time: unix_time,
            end_time: None,
            signed_in_session_id: Some(signed_in_session_id.to_string()),
            signed_out_session_id: None,
            version: 1,
            nitc_event_id: None,
            nitc_participant_id: None,
            nitc_exported_version: None,
            deleted: None,
            created_at: Some(unix_time),
            updated_at: Some(unix_time),
        })
    }
    async fn create_period(
        &self,
        person_id: &str,
        location_id: &str,
        category_id: &str,
        start_time: u64,
        end_time: u64,
        comment: Option<&str>,
    ) -> db::Result<Period> {
        if self.read_only {
            return Err(db::Error::MutationDisabled);
        }
        let id = new_id();
        let now = crate::clock::now_sec();

        let mut put = self
            .client
            .put_item()
            .table_name(self.table_name("period"))
            .item("id", AttributeValue::S(id.clone()))
            .item("person_id", AttributeValue::S(person_id.to_string()))
            .item("location_id", AttributeValue::S(location_id.to_string()))
            .item("start_time", AttributeValue::N(start_time.to_string()))
            .item("end_time", AttributeValue::N(end_time.to_string()))
            .item("category_id", AttributeValue::S(category_id.to_string()))
            .item("location_live", AttributeValue::S(location_id.to_string()))
            .item("v", AttributeValue::N("1".to_string()))
            .item("created_at", AttributeValue::N(now.to_string()))
            .item("updated_at", AttributeValue::N(now.to_string()))
            .return_consumed_capacity(ReturnConsumedCapacity::Total);

        // Omit the attribute entirely when there's no comment rather than storing
        // Null (see the omit-over-Null note in CLAUDE.md).
        if let Some(comment) = comment {
            put = put.item("comment", AttributeValue::S(comment.to_string()));
        }

        let resp = put
            .send()
            .await
            .map_err(|e| Error::Infrastructure(sdk_err_msg(e)))?;
        record_capacity("create_period", resp.consumed_capacity(), CapKind::Write);

        Ok(Period {
            id,
            person_id: Some(person_id.to_string()),
            guest_name: None,
            comment: comment.map(|c| c.to_string()),
            location_id: location_id.to_string(),
            category_id: Some(category_id.to_string()),
            start_time,
            end_time: Some(end_time),
            signed_in_session_id: None,
            signed_out_session_id: None,
            version: 1,
            nitc_event_id: None,
            nitc_participant_id: None,
            nitc_exported_version: None,
            deleted: None,
            created_at: Some(now),
            updated_at: Some(now),
        })
    }
    async fn update_period(&self, id: &str, change: db::PeriodUpdateShape<'_>) -> db::Result<u64> {
        if self.read_only {
            return Err(db::Error::MutationDisabled);
        }
        // Every shape `ADD v :one` and reads it back via `ReturnValue::UpdatedNew`,
        // so callers that publish a realtime event for this mutation (see
        // `graphql/events.rs`) don't need a second read to learn the new version.
        let new_version = match change {
            db::PeriodUpdateShape::Fields {
                person_id,
                location_id,
                category_id,
                start_time,
                end_time,
                comment,
            } => {
                // The comment is a three-state update: leave it untouched, clear
                // it, or set it. `comment` is a DynamoDB reserved word, so when we
                // touch it we reference it via the `#comment` expression attribute
                // name (omit-over-Null on clear, see CLAUDE.md).
                let update_expr = match comment {
                    None => {
                        "SET person_id = :person_id, location_id = :location_id, start_time = :start_time, end_time = :end_time, category_id = :category_id, location_live = :location_id, updated_at = :updated_at REMOVE location_open ADD v :one"
                    }
                    Some(Some(_)) => {
                        "SET person_id = :person_id, location_id = :location_id, start_time = :start_time, end_time = :end_time, category_id = :category_id, location_live = :location_id, #comment = :comment, updated_at = :updated_at REMOVE location_open ADD v :one"
                    }
                    Some(None) => {
                        "SET person_id = :person_id, location_id = :location_id, start_time = :start_time, end_time = :end_time, category_id = :category_id, location_live = :location_id, updated_at = :updated_at REMOVE location_open, #comment ADD v :one"
                    }
                };
                let mut update = self
                    .client
                    .update_item()
                    .table_name(self.table_name("period"))
                    .key("id", AttributeValue::S(id.to_string()))
                    .condition_expression("attribute_exists(id)")
                    .update_expression(update_expr)
                    .expression_attribute_values(
                        ":person_id",
                        AttributeValue::S(person_id.to_string()),
                    )
                    .expression_attribute_values(
                        ":location_id",
                        AttributeValue::S(location_id.to_string()),
                    )
                    .expression_attribute_values(
                        ":start_time",
                        AttributeValue::N(start_time.to_string()),
                    )
                    .expression_attribute_values(
                        ":end_time",
                        AttributeValue::N(end_time.to_string()),
                    )
                    .expression_attribute_values(
                        ":category_id",
                        AttributeValue::S(category_id.to_string()),
                    )
                    .expression_attribute_values(":one", AttributeValue::N("1".to_string()))
                    .expression_attribute_values(
                        ":updated_at",
                        AttributeValue::N(crate::clock::now_sec().to_string()),
                    );
                // Only reference `#comment` when we're actually setting or clearing it.
                if comment.is_some() {
                    update = update.expression_attribute_names("#comment", "comment");
                }
                if let Some(Some(comment)) = comment {
                    update = update.expression_attribute_values(
                        ":comment",
                        AttributeValue::S(comment.to_string()),
                    );
                }
                let resp = update
                    .return_values(ReturnValue::UpdatedNew)
                    .return_consumed_capacity(ReturnConsumedCapacity::Total)
                    .send()
                    .await
                    .map_err(|e| map_update_err(e, format!("Period {}", id)))?;
                record_capacity("update_period", resp.consumed_capacity(), CapKind::Write);
                parse_new_version(&resp)?
            }
            db::PeriodUpdateShape::TimeCategory {
                start_time,
                end_time,
                category_id,
                signed_out_session_id,
                comment,
                expected_version,
            } => {
                // Build the SET/REMOVE clauses dynamically since both the session
                // reference and the three-state comment are optional. `comment` is
                // a DynamoDB reserved word, referenced via `#comment` when touched
                // (omit-over-Null on clear, see CLAUDE.md).
                let mut set_clauses = vec![
                    "start_time = :start_time",
                    "end_time = :end_time",
                    "category_id = :category_id",
                    "updated_at = :updated_at",
                ];
                let mut remove_clauses = vec!["location_open"];
                if signed_out_session_id.is_some() {
                    set_clauses.push("signed_out_session_id = :signed_out_session_id");
                }
                match comment {
                    Some(Some(_)) => set_clauses.push("#comment = :comment"),
                    Some(None) => remove_clauses.push("#comment"),
                    None => {}
                }
                let update_expr = format!(
                    "SET {} REMOVE {} ADD v :one",
                    set_clauses.join(", "),
                    remove_clauses.join(", "),
                );
                let mut update = self
                    .client
                    .update_item()
                    .table_name(self.table_name("period"))
                    .key("id", AttributeValue::S(id.to_string()))
                    .condition_expression(if expected_version.is_some() {
                        // Optimistic: lose cleanly to a concurrent edit or sign-out
                        // (a kiosk, another device) instead of overwriting it.
                        "attribute_exists(id) AND v = :expected_version AND attribute_not_exists(end_time)"
                    } else {
                        "attribute_exists(id)"
                    })
                    .update_expression(update_expr)
                    .expression_attribute_values(
                        ":start_time",
                        AttributeValue::N(start_time.to_string()),
                    )
                    .expression_attribute_values(
                        ":end_time",
                        AttributeValue::N(end_time.to_string()),
                    )
                    .expression_attribute_values(
                        ":category_id",
                        AttributeValue::S(category_id.to_string()),
                    )
                    .expression_attribute_values(":one", AttributeValue::N("1".to_string()))
                    .expression_attribute_values(
                        ":updated_at",
                        AttributeValue::N(crate::clock::now_sec().to_string()),
                    );
                if let Some(expected) = expected_version {
                    update = update.expression_attribute_values(
                        ":expected_version",
                        AttributeValue::N(expected.to_string()),
                    );
                }
                if let Some(session_id) = signed_out_session_id {
                    update = update.expression_attribute_values(
                        ":signed_out_session_id",
                        AttributeValue::S(session_id.to_string()),
                    );
                }
                if comment.is_some() {
                    update = update.expression_attribute_names("#comment", "comment");
                }
                if let Some(Some(comment)) = comment {
                    update = update.expression_attribute_values(
                        ":comment",
                        AttributeValue::S(comment.to_string()),
                    );
                }
                let resp = update
                    .return_values(ReturnValue::UpdatedNew)
                    .return_consumed_capacity(ReturnConsumedCapacity::Total)
                    .send()
                    .await
                    .map_err(|e| {
                        if expected_version.is_some() && is_conditional_check_failed(&e) {
                            db::Error::Conflict(format!("Period {} changed or already ended", id))
                        } else {
                            map_update_err(e, format!("Period {}", id))
                        }
                    })?;
                record_capacity("update_period", resp.consumed_capacity(), CapKind::Write);
                parse_new_version(&resp)?
            }
            db::PeriodUpdateShape::Guest {
                guest_name,
                start_time,
                end_time,
                comment,
            } => {
                // Guest periods have no person or category, so this only touches
                // the name, times, and the three-state comment. `comment` is a
                // DynamoDB reserved word, referenced via `#comment` when touched
                // (omit-over-Null on clear, see CLAUDE.md).
                let mut set_clauses = vec![
                    "guest_name = :guest_name",
                    "start_time = :start_time",
                    "end_time = :end_time",
                    "updated_at = :updated_at",
                ];
                let mut remove_clauses = vec!["location_open"];
                match comment {
                    Some(Some(_)) => set_clauses.push("#comment = :comment"),
                    Some(None) => remove_clauses.push("#comment"),
                    None => {}
                }
                let update_expr = format!(
                    "SET {} REMOVE {} ADD v :one",
                    set_clauses.join(", "),
                    remove_clauses.join(", "),
                );
                let mut update = self
                    .client
                    .update_item()
                    .table_name(self.table_name("period"))
                    .key("id", AttributeValue::S(id.to_string()))
                    .condition_expression("attribute_exists(id)")
                    .update_expression(update_expr)
                    .expression_attribute_values(
                        ":guest_name",
                        AttributeValue::S(guest_name.to_string()),
                    )
                    .expression_attribute_values(
                        ":start_time",
                        AttributeValue::N(start_time.to_string()),
                    )
                    .expression_attribute_values(
                        ":end_time",
                        AttributeValue::N(end_time.to_string()),
                    )
                    .expression_attribute_values(":one", AttributeValue::N("1".to_string()))
                    .expression_attribute_values(
                        ":updated_at",
                        AttributeValue::N(crate::clock::now_sec().to_string()),
                    );
                if comment.is_some() {
                    update = update.expression_attribute_names("#comment", "comment");
                }
                if let Some(Some(comment)) = comment {
                    update = update.expression_attribute_values(
                        ":comment",
                        AttributeValue::S(comment.to_string()),
                    );
                }
                let resp = update
                    .return_values(ReturnValue::UpdatedNew)
                    .return_consumed_capacity(ReturnConsumedCapacity::Total)
                    .send()
                    .await
                    .map_err(|e| map_update_err(e, format!("Period {}", id)))?;
                record_capacity("update_period", resp.consumed_capacity(), CapKind::Write);
                parse_new_version(&resp)?
            }
            db::PeriodUpdateShape::AutoClose {
                end_time,
                comment,
                expected_version,
            } => {
                let resp = self
                    .client
                    .update_item()
                    .table_name(self.table_name("period"))
                    .key("id", AttributeValue::S(id.to_string()))
                    .condition_expression(
                        "attribute_exists(id) AND v = :expected_version AND attribute_not_exists(end_time)",
                    )
                    .update_expression(
                        "SET end_time = :end_time, #comment = :comment, updated_at = :updated_at REMOVE location_open ADD v :one",
                    )
                    .expression_attribute_names("#comment", "comment")
                    .expression_attribute_values(
                        ":expected_version",
                        AttributeValue::N(expected_version.to_string()),
                    )
                    .expression_attribute_values(
                        ":end_time",
                        AttributeValue::N(end_time.to_string()),
                    )
                    .expression_attribute_values(
                        ":comment",
                        AttributeValue::S(comment.to_string()),
                    )
                    .expression_attribute_values(
                        ":updated_at",
                        AttributeValue::N(crate::clock::now_sec().to_string()),
                    )
                    .expression_attribute_values(":one", AttributeValue::N("1".to_string()))
                    .return_values(ReturnValue::UpdatedNew)
                    .return_consumed_capacity(ReturnConsumedCapacity::Total)
                    .send()
                    .await
                    .map_err(|e| {
                        if is_conditional_check_failed(&e) {
                            db::Error::Conflict(format!("Period {} changed or already ended", id))
                        } else {
                            map_update_err(e, format!("Period {}", id))
                        }
                    })?;
                record_capacity("update_period", resp.consumed_capacity(), CapKind::Write);
                parse_new_version(&resp)?
            }
            db::PeriodUpdateShape::Delete => {
                let deleted_time = crate::clock::now_sec().to_string();

                let resp = self
                    .client
                    .update_item()
                    .table_name(self.table_name("period"))
                    .key("id", AttributeValue::S(id.to_string()))
                    .condition_expression("attribute_exists(id)")
                    .update_expression(
                        "SET deleted = :deleted, updated_at = :updated_at REMOVE location_open, location_live ADD v :one",
                    )
                    .expression_attribute_values(":deleted", AttributeValue::N(deleted_time.clone()))
                    .expression_attribute_values(":updated_at", AttributeValue::N(deleted_time))
                    .expression_attribute_values(":one", AttributeValue::N("1".to_string()))
                    .return_values(ReturnValue::UpdatedNew)
                    .return_consumed_capacity(ReturnConsumedCapacity::Total)
                    .send()
                    .await
                    .map_err(|e| map_update_err(e, format!("Period {}", id)))?;
                record_capacity("update_period", resp.consumed_capacity(), CapKind::Write);
                parse_new_version(&resp)?
            }
        };

        Ok(new_version)
    }
    async fn list_open_periods(&self) -> db::Result<Vec<db::Result<Period>>> {
        let mut periods = Vec::new();
        let mut exclusive_start_key = None;
        loop {
            let resp = self
                .client
                .scan()
                .table_name(self.table_name("period"))
                .index_name("location_open-start_time-index")
                .set_exclusive_start_key(exclusive_start_key.take())
                .return_consumed_capacity(ReturnConsumedCapacity::Total)
                .send()
                .await
                .map_err(|e| Error::Infrastructure(sdk_err_msg(e)))?;
            record_capacity("list_open_periods", resp.consumed_capacity(), CapKind::Read);
            periods.extend(
                hydrate_items_lenient(resp.items)
                    .into_iter()
                    .map(|row| row.map_err(db::Error::from)),
            );
            exclusive_start_key = resp.last_evaluated_key;
            if exclusive_start_key.is_none() {
                return Ok(periods);
            }
        }
    }
    async fn scan_periods(
        &self,
        cursor: Option<db::ScanCursor>,
        limit: i32,
    ) -> db::Result<db::ScanPage<Period>> {
        self.scan_page("scan_periods", "period", cursor, limit)
            .await
    }
    async fn bump_period_version(&self, period_id: &str) -> db::Result<u64> {
        if self.read_only {
            return Err(db::Error::MutationDisabled);
        }
        let resp = self
            .client
            .update_item()
            .table_name(self.table_name("period"))
            .key("id", AttributeValue::S(period_id.to_string()))
            .update_expression("ADD v :one")
            .expression_attribute_values(":one", AttributeValue::N("1".to_string()))
            .return_values(ReturnValue::AllNew)
            .return_consumed_capacity(ReturnConsumedCapacity::Total)
            .send()
            .await
            .map_err(|e| Error::Infrastructure(sdk_err_msg(e)))?;
        record_capacity(
            "bump_period_version",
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
}
